"""Drive a published map, validate the wet restore and display the physical ford profile."""
from hashlib import sha256
from math import hypot
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import base64
import io
import json


_HEADER = ("tick,x,ground_y,z,speed_raw,blocked,near_liquid,mass,cells,active,absorbed,vapor,"
           "bed_y,bed_liquid,axis_liquid,grounded,sole_supported,sole_wet,wet_sole_x,"
           "wet_sole_y_raw,wet_sole_z,contact,bed_column,units_per_voxel,"
           "bed_end,tread_columns,tread_x,tread_y_raw,tread_z,tread_bed,tread_cell,tread_liquid")
_RECEIPT = re.compile(
    r"(Tank|Strider) terrain=([0-9a-f]{16}) start=\[(\d+), (\d+), (\d+)\] "
    r"goal=\[(\d+), (\d+), (\d+)\] entered=(\d+) wet_save=(\d+) last_wet=(\d+) "
    r"wet_ticks=(\d+) arrived=(\d+) units=(\d+) restored_tail=([0-9a-f]{16}) workers=1 "
    r"channel_entered=(\d+) channel_last_wet=(\d+) seeded_span_dm=(\d+)\.\.(\d+) "
    r"axis=([01]) footprint=(-?\d+)\.\.(-?\d+) radius=(\d+)\r?\n"
    r"route=(\d+,\d+,\d+,\d+) scene_sha256=([0-9a-f]{64}) "
    r"csv_sha256=([0-9a-f]{64}) wet_sha256=([0-9a-f]{64})(?:\r?\n)?")
_ROW = re.compile(r"-?(?:0|[1-9]\d{0,19})(?:,-?(?:0|[1-9]\d{0,19})){31}")


def _check(ok, where):
    if not ok:
        raise ValueError(f"Invalid ford-contact report ({where})")


def _member(folder, name, limit):
    path = folder / name
    _check(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= limit, name)
    return path


def _proof(samples, span, first, save, last):
    # Crossing::observe counts distinct visited stations. A later wet pass wins.
    visited = {}
    hits = {}
    for tick, (i, wet) in enumerate(samples):
        if 0 <= i < span:
            visited[i] = wet or visited.get(i, False)
            if wet:
                hits[tick] = i
    bank = (span + 2) // 3
    _check(2 * sum(visited.values()) > len(visited), "wet majority")
    _check(first == next((t for t, i in hits.items() if i < bank), None), "entry third")
    checkpoint = next((t for t, i in hits.items() if t > first and i >= span // 2
                       and t-1 in hits and t+1 in hits), None)
    _check(save == checkpoint, "wet neighbours")
    _check(last == max((t for t, i in hits.items() if t > save and i >= span-bank),
                       default=None), "exit third")


def load_trip(folder: Path, *, terrain: str, scene_sha256: str) -> dict:
    """Validate a replay receipt and return the small numeric profile used by the viewer."""
    receipt = _member(folder, "verified.txt", 4096).read_bytes().decode("ascii")
    m = _RECEIPT.fullmatch(receipt)
    _check(m and m[2] == terrain and m[25] == scene_sha256, "scene or terrain")
    route = list(map(int, m[24].split(",")))
    x0, y0, z0, x1, y1, z1, enter, save, leave, count, end, units = map(int, m.groups()[2:14])
    first, last, a, b, axis, lo, hi, radius = map(int, m.groups()[15:23])
    _check(route == [x0, z0, x1, z1] and max(*route, y0, y1) < 16384, "route")
    dx, dz = x1-x0, z1-z0
    length = max(abs(dx), abs(dz))
    _check(abs((dx, dz)[axis]) == length and 2 <= radius <= 17 and -16384 < lo <= 0 < hi <= 16384
           and radius < a < b <= length-radius, "geometry")
    _check(0 < enter <= first < save < last <= leave < end <= 20000
           and 0 < units < 2**64, "clock or mass")

    data = _member(folder, "contact.csv", 512 * (end+2)).read_bytes()
    _check(sha256(data).hexdigest() == m[26], "contact.csv hash")
    lines = data.decode("ascii").replace("\r\n", "\n").removesuffix("\n").split("\n")
    _check(len(lines) == end+2 and lines[0] == _HEADER, "CSV schema or length, rebuild ford-contact and rerun")
    walk = m[1] == "Strider"
    track, samples, wet = [], [], []
    side = 1-axis
    previous = (x0, z0, 0)
    for t, line in enumerate(lines[1:]):
        _check(_ROW.fullmatch(line), f"CSV row {t}")
        (tick, x, y, z, speed, blocked, near, mass, cells, active, absorbed, vapor,
         bed, water, axis_water, grounded, supported, soles, sx, sy, sz, contact,
         column, full, top, tread_columns, tx, ty, tz, bottom, cell, fill) = map(int, line.split(","))
        if t == 0:
            capacity = full
            _check((x, y, z) == (x0, y0, z0) and not (absorbed or vapor), "start")
        free = mass - absorbed - vapor
        _check(tick == t and mass == units and 16 <= full == capacity <= 4096
               and min(cells, active, absorbed, vapor, near, water, axis_water, column) >= 0
               and max(cells, near, column, axis_water) <= free <= cells * 1_000_000
               and active < 2**64 and max(water, axis_water) <= 1_000_000
               and water <= column and bool(column) == bool(water) and (bed or not water),
               f"water ledger {t}")
        _check(blocked in (0, 1) and grounded in (0, 1) and 0 <= soles <= supported
               and (walk or not supported) and -2**63 <= speed < 2**63
               and 0 <= min(x, y, z, bed) and max(x, y, z) < 16384 and bed <= 16384,
               f"pose {t}")
        _check((0 <= min(sx, sy, sz) and max(sx, sz, sy >> 32) < 16384) if soles else
               (sx, sy, sz) == (-1, -1, -1), f"sole {t}")
        # Consecutive occupied cells, not a height inferred from compressed volume.
        layers = top - bed
        _check(bed <= top <= 16384 and bool(layers) == bool(water)
               and water + max(0, layers-1) <= column <= water + max(0, layers-1)*1_000_000,
               f"connected column {t}")
        _check(0 <= tread_columns <= 16384**2 and not (walk and tread_columns),
               f"tread samples {t}")
        tread = (tx, ty, tz, bottom, cell, fill) != (-1,)*6
        if tread:
            gap = ty - (cell << 32)
            _check(tread_columns and 0 <= min(tx, tz) and max(tx, tz) < 16384
                   and 0 < bottom <= cell < 16384 and 0 < fill <= min(free, 1_000_000)
                   and 0 <= gap*full <= min(fill, full) << 32, f"tread contact {t}")
        # Minimum clock rate is 20 Hz. Allow integer cell quantization.
        px, pz, v = previous
        _check(max(abs(x-px), abs(z-pz)) <= 1 + max(abs(speed), abs(v)) // (20 << 32),
               f"discontinuity {t}")
        previous = (x, z, speed)
        p = ((x, z)[axis] - route[axis]) * (1 if (dx, dz)[axis] > 0 else -1)
        lane = (route[side]*(length-p) + route[side+2]*p + length//2) // length
        offset = lane - (x, z)[side]
        _check((offset != 0 or axis_water == water) if 0 <= p <= length else axis_water == 0,
               f"axis {t}")
        touching = grounded and (soles > 0 if walk else tread and near > 0 and y >= bed and y-4 < top)
        _check(contact == (4*min(water, axis_water) >= full and touching), f"contact {t}")
        if contact:
            wet.append(t)
        dry = not (near or water or soles or tread_columns)
        _check((t != 0 or dry) and (dry and max(abs(x-x1), abs(z-z1)) <= radius) == (t == end),
               f"dry start or arrival {t}")
        samples.append((p-a, contact and lo <= offset < hi))
        track.append([x, y, z, near, bed, column/full, supported, soles, contact, tread_columns, int(tread)])

    _check(wet and (wet[0], wet[-1], len(wet)) == (enter, leave, count), "wet ticks")
    _proof(samples, b-a, first, save, last)
    _check(_hash(_member(folder, "wet.bin", 512 << 20)) == m[27], "wet.bin hash")
    return dict(actor="Шагоход" if walk else "Танк", walk=walk, delta=hypot(dx, dz),
                first=first, last=last, span=b-a, enter=enter, save=save, exit=leave+1,
                end=end, tail=m[15], track=track, route=route)


def routes(args):
    """Use native half-open windows or one explicit pair of dry endpoints."""
    items = [(flag, *rect) for flag, values in (("--ford", args.ford), ("--ford-x", args.ford_x))
             for rect in (values or ())]
    if not 1 <= args.ticks <= 20_000:
        raise ValueError("--ticks must be in 1..20000")
    if args.start or args.goal:
        if not args.start or not args.goal or len(items) > 1:
            raise ValueError("Use --from and --to together with at most one window")
        return [(*(items[0] if items else ()), "--from", *args.start, "--to", *args.goal)]
    if not items:
        raise ValueError("Specify --ford or --ford-x or a pair of --from and --to coordinates in dm")
    return items


def _route_points(path):
    if "--from" in path:
        start = path.index("--from")
        return [*path[start+1:start+3], *path[start+4:start+6]]
    flag, x, z, x1, z1 = path
    if flag == "--ford":
        mid = x + (x1-x)//2
        return [mid, z, mid, z1-1]
    mid = z + (z1-z)//2
    return [x, mid, x1-1, mid]


def relief(meta, plane):
    """Hillshade the existing survey. Blue is reserved for measured liquid."""
    import numpy as np
    from PIL import Image

    x, z = meta["size_dm"]
    pitch = meta["step_dm"]
    if meta["layer_layout"][0] != ["normal_x", "normal_z", "height_low", "height_high"]:
        raise ValueError("Missing height plane")
    cells = np.frombuffer(plane, dtype="u1").reshape(z//pitch, x//pitch, 4)
    h = cells[:, :, 2].astype("f4") + 256 * cells[:, :, 3].astype("f4")
    gz, gx = np.gradient(h, pitch)
    diffuse = np.clip((.68 + .44*gx + .58*gz) / np.sqrt(1 + gx*gx + gz*gz), 0, 1)
    height = (h-h.min()) / max(24., float(h.max()-h.min()))
    shade = np.array([21, 30, 30]) + diffuse[..., None]*[44, 54, 46] + height[..., None]*[62, 50, 37]
    image = Image.fromarray(shade.astype("u1"))
    out = io.BytesIO()
    image.save(out, "PNG")
    return base64.b64encode(out.getvalue()).decode("ascii")


def _hash(path):
    digest = sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def _bind(folder, scene_sha256):
    # Only bind files produced inside the private, newly created run directory.
    # The probe publishes its receipt after comparing the complete restored tail.
    receipt = _member(folder, "verified.txt", 4096)
    raw = receipt.read_bytes().decode("ascii").rstrip("\r\n")
    csv = _hash(_member(folder, "contact.csv", 512*20002))
    wet = _hash(_member(folder, "wet.bin", 512 << 20))
    receipt.write_bytes(f"{raw} scene_sha256={scene_sha256} csv_sha256={csv} wet_sha256={wet}\n".encode("ascii"))


def launch_hint(folder, root, record):
    """Offer text for PowerShell, never a machine-specific path or executable link."""
    path = folder.resolve()
    relative = path.relative_to(root).as_posix() if path.is_relative_to(root) else ""
    if relative in ("", ".") or not re.fullmatch(r"[\w. /()\-]+", relative):
        relative = "out/map"
        note = "Это пример. Замените out/map путём к папке карты с world.json."
    else:
        note = "Если карту перенесли, замените путь в команде папкой с world.json."
    if "source/spawn.json" in record["files"] or record.get("zones", 0):
        mode = "Карта откроется с управлением машиной на старте карты. Приказ проезда задайте в игре."
    elif record.get("zones") == 0:
        mode = "Карта откроется в обзоре. Для управления танком выберите его старт в редакторе и соберите карту заново."
    else:
        mode = "При запуске игра использует настройки старта самой карты."
    return f"./scripts/play-range.ps1 -WorldFolder '{relative}'", note, mode


def prove(folder, out, record, meta, overview, paths, vehicle, ticks, probe, run):
    files = record["files"]
    scene = folder / "scene.ron"
    terrain = meta["ground_key"]
    manifest = _hash(folder / "world.json")
    exe = _hash(probe)
    actors = ("tank", "strider") if vehicle == "both" else (vehicle,)
    results = []
    scripts = Path(__file__).resolve().parent
    hz = int((scripts.parent / "data/tick-rate.ron").read_text(encoding="ascii").strip())
    _check(hz in (20, 30), "clock")
    out.parent.mkdir(parents=True, exist_ok=True)
    # A partial pass or a failed replay must never replace an earlier result.
    with TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp) / "ford"
        stage.mkdir()
        for number, path in enumerate(paths, 1):
            for kind in actors:
                dest = stage / f"{number}-{kind}"
                _check(_hash(scene) == files["scene.ron"], "scene before driving")
                run(probe, kind, dest, "--scene", scene, *path, "--ticks", ticks)
                _check(_hash(scene) == files["scene.ron"], "scene after driving")
                _bind(dest, files["scene.ron"])
                trip = load_trip(dest, terrain=terrain, scene_sha256=files["scene.ron"])
                _check(trip["walk"] == (kind == "strider"), "requested vehicle")
                _check(trip["route"] == _route_points(path), "requested route")
                _check(trip["end"] <= ticks, "requested limit")
                trip.update(ford=number, name=f"Брод {number}")
                results.append(trip)
                print(dest.name, "wet save", trip["save"], "arrival", trip["end"], trip["tail"])
        _check(_hash(probe) == exe and _hash(folder / "world.json") == manifest
               and _hash(folder / "surface/survey.bin") == files["surface/survey.bin"],
               "native probe or source changed")
        summary = dict(schema="studio-ford/1", scene_sha256=files["scene.ron"],
                       world_sha256=manifest, probe_sha256=exe, terrain=terrain,
                       size=meta["size_dm"], hz=hz, trips=results)
        report = json.dumps(summary, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        (stage / "report.json").write_text(report+"\n", encoding="utf8")
        template = (scripts / "studio_world/ford.html").read_text(encoding="utf8")
        page = template.replace("/*PROOF*/{}", report.replace("<", "\\u003c"))
        command, note, mode = launch_hint(folder, scripts.parent, record)
        page = page.replace("__RELIEF__", overview).replace("__MAP_NOTE__", note).replace("__MAP_MODE__", mode)
        (stage / "index.html").write_text(page.replace("__MAP_COMMAND__", command), encoding="utf8")
        if out.exists() or out.is_symlink():
            raise ValueError("Ford output already exists")
        stage.rename(out)
