"""Native, bounded, background captures used by map QA and galleries."""
from hashlib import sha256
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target/release" / ("blast.exe" if os.name == "nt" else "blast")


FAILURES = (b"panicked", b"ERROR", b"DeviceLost")
CONTACT_SAMPLES = 72


def contact_logged(data, expected):
    """Allow a fractional fill but require the probe's own wet cell and mode."""
    x, y, z, method = expected
    hits = re.findall(r"WATER_CONTACT mode=(\w+) pos=\[([^\]]+)\]", data)
    if len(hits) != 1 or hits[0][0] != method:
        return False
    try:
        u, v, w = map(float, hits[0][1].split(","))
    except ValueError:
        return False
    return u == x + .5 and w == z + .5 and y - 1 < v <= y


def run_capture(cmd, env, log, timeout=600):
    """Stop only this child on a fatal shader/device error, including mid-line."""
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    with log.open("wb") as stream, log.open("rb") as reader, subprocess.Popen(
            cmd, cwd=ROOT, env=env, stdout=stream, stderr=subprocess.STDOUT,
            creationflags=flags) as child:
        deadline = time.monotonic() + timeout
        tail = b""
        overlap = max(map(len, FAILURES)) - 1
        try:
            while True:
                left = deadline - time.monotonic()
                if left <= 0:
                    raise RuntimeError(f"Native capture timed out after {timeout} s. See {log}")
                try:
                    child.wait(timeout=min(.5, left))
                except subprocess.TimeoutExpired:
                    pass
                while chunk := reader.read(65536):
                    block = tail + chunk
                    for needle in FAILURES:
                        if needle in block:
                            raise RuntimeError(f"Native capture reported {needle.decode()}. See {log}")
                    tail = block[-overlap:]
                if child.returncode is not None:
                    if child.returncode:
                        raise RuntimeError(f"Native capture failed ({child.returncode}). See {log}")
                    return
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


def png_size(file):
    with file.open("rb") as f:
        header = f.read(24)
    if len(header) != 24 or not header.startswith(b"\x89PNG\r\n\x1a\n") or header[12:16] != b"IHDR":
        raise ValueError(f"Expected a PNG capture: {file}")
    return struct.unpack(">II", header[16:])


def capture_limits(env, paused):
    """Paused proofs need stable frames, not a high refresh rate.

    Keep historical live-film timing unless the caller asks for a lower cap.
    These values are scoped to this subprocess, never installed system-wide.
    """
    def setting(key, default, ceiling):
        value = env.get(key, str(default))
        if not value.isascii() or not value.isdecimal() or not 1 <= int(value) <= ceiling:
            raise ValueError(f"{key} must be in 1..{ceiling}")
        return int(value)
    fps = setting("RTS_VOX_CAPTURE_FPS", 15 if paused else 200, 200)
    workers = setting("RTS_VOX_CAPTURE_WORKERS", 1 if paused else 2, 2)
    if env.get("RAYON_NUM_THREADS") == "1":
        workers = 1
    return fps, workers


def path_evidence(data, views):
    """Require a recorded dispatch before the first shot and no fallback during the series.

    This proves the selected render path. Per-pixel light coverage is measured
    separately because sky, diagnostic views and failed samples can have none.
    """
    return _route_evidence(data, views, paths=True)


def control_evidence(data, views):
    """Require the same ready terrain on an untreated motion route."""
    return _route_evidence(data, views, paths=False)


def _route_evidence(data, views, *, paths):
    state = None
    complete = False
    count = 0
    for line in data.splitlines():
        if not paths and line.startswith("PT_LIGHT pass="):
            raise ValueError("Unexpected path lighting in control")
        if paths and line.startswith("PT_LIGHT "):
            if line.startswith("PT_LIGHT pass=path_trace+temporal+spatial "):
                values = dict(re.findall(r"([a-z_]+)=([^ ]+)", line))
                if (values.get("forward_pbr") != "true"
                        or not re.fullmatch(r"[1-9][0-9]*x[1-9][0-9]*", values.get("size", ""))
                        or values.get("steps") not in {"1", "2"}
                        or values.get("stride") not in {"1", "2", "3", "4"}
                        or values.get("spp") not in {"1", "2", "3", "4"}
                        or values.get("gloss_period") not in {"0", "1", "2", "4"}
                        or not re.fullmatch(r"[1-9][0-9]{0,5}", values.get("query_ceiling", ""))
                        or not 1 <= int(values["query_ceiling"]) <= 450_000):
                    raise ValueError(f"Unverified forward lighting: {line}")
                state = values
            elif count:
                raise ValueError(f"Path lighting interrupted during capture: {line}")
            else:
                state = None  # A pipeline may be compiling during warm-up.
        elif line.startswith("TERRAIN_FRAME "):
            if ((paths and not state) or f"index={count}" not in line.split()
                    or "ready=true" not in line.split()):
                reason = "path lighting or terrain" if paths else "control terrain"
                raise ValueError(f"Missing {reason} for view {count}")
            count += 1
        elif line.startswith("CAPTURE complete"):
            complete = line.rstrip() == f"CAPTURE complete: {views} images"
            break
    if not complete or (paths and not state) or count != views or count < 1:
        kind = "path" if paths else "control"
        raise ValueError(f"Expected {views} verified {kind} views, got {count}")
    return state if paths else count


LINEAR_STAGES = ("main", "composite")


def linear_frames(folder, log, count):
    """Match both native linear readbacks to every paused card index."""
    size = 8 * 1280 * 720
    frames = {stage: [Path(folder) / f"{i:04}.{stage}.rgba16f" for i in range(count)]
              for stage in LINEAR_STAGES}
    required = {p for series in frames.values() for p in series}
    records = [line for line in log.splitlines() if line.startswith("METER_LINEAR ")]
    proof = [f"METER_LINEAR index={i} stage={stage} rgba16f=1280x720 bytes={size}"
             for i in range(count) for stage in LINEAR_STAGES]
    if (count < 1 or sorted(records) != sorted(proof)
            or set(Path(folder).glob("*.rgba16f")) != required
            or any(p.stat().st_size != size for p in required)):
        raise ValueError("Missing or incomplete linear light card readback")
    return frames


def _kit_loaded(data, stamp):
    # Recipes::load can reject an external kit and continue with stock geometry.
    # A later WORLD_KIT origin=... counter says nothing about the manifest.
    lines = data.splitlines()
    hits = [i for i, line in enumerate(lines) if line.startswith("WORLD_KIT loaded")]
    first = next((i for i, line in enumerate(lines)
                  if line.startswith(("TERRAIN_FRAME ", "CAPTURE complete"))), -1)
    if (len(hits) != 1 or hits[0] >= first
            or lines[hits[0]] != f"WORLD_KIT loaded manifest_sha256={stamp}"
            or any(line.startswith("world-kit ") for line in lines)):
        raise ValueError("Native capture did not confirm the requested world-kit before the first frame")


def _tree_stamps(paths):
    stamps = {}
    for key, path in paths.items():
        limit = {"library": 8 << 20, "needles": 5592404, "pines": 5592404, "leaves": 1398100}[key]
        if not path.is_file() or not 0 < path.stat().st_size <= limit:
            raise ValueError(f"Invalid --tree-{key} file size")
        with path.open("rb") as stream:
            data = stream.read(limit + 1)
        if len(data) > limit or (key != "library" and len(data) != limit):
            raise ValueError(f"Invalid --tree-{key} file size")
        stamps[key] = sha256(data).hexdigest()
    return stamps


def _trees_loaded(data, stamps):
    lines = data.splitlines()
    loaded = [i for i, line in enumerate(lines) if line.startswith("TREE_LIBRARY loaded")]
    bound = [i for i, line in enumerate(lines) if line.startswith("TREE_LIBRARY bound")]
    first = next((i for i, line in enumerate(lines)
                  if line.startswith(("TERRAIN_FRAME ", "CAPTURE complete"))), -1)
    if (len(loaded) != 1 or not bound or not loaded[0] < bound[0] < first
            or any(line.startswith(("--tree-library:", "world-kit ")) for line in lines)):
        raise ValueError("Tree library was not loaded and bound before the first frame")
    receipt = re.fullmatch(
        r"TREE_LIBRARY loaded sha256=(?P<library>[0-9a-f]{64}) needles_sha256=(?P<needles>[0-9a-f]{64}) "
        r"pines_sha256=(?P<pines>[0-9a-f]{64}) leaves_sha256=(?P<leaves>[0-9a-f]{64}) target=(range|studio)",
        lines[loaded[0]])
    if not receipt or any(receipt[k] != v for k, v in stamps.items()):
        raise ValueError("Tree library hash mismatch or malformed receipt")
    target = receipt[5]
    counts = (28,) if target == "range" else (12, 16)
    expected = {f"TREE_LIBRARY bound target={target} parts={n}" for n in counts}
    if any(lines[i] not in expected for i in bound):
        raise ValueError("Wrong tree library bindings")


def _studio_water(lines, frames, complete, *, expect_water, allow_old_water_log):
    """Only the paused Studio route has one optical mode and one generation."""
    markers = [i for i, line in enumerate(lines) if line.startswith("WATER_FRAME")]
    if not markers and allow_old_water_log:
        return [None] * len(frames)
    if len(markers) != len(frames):
        raise ValueError("Expected one WATER_FRAME per view. Rebuild blast for water evidence.")
    water = []
    for i, at in enumerate(markers):
        end = frames[i+1] if i+1 < len(frames) else complete
        match = re.fullmatch(
            rf"WATER_FRAME index={i} generation=([0-9]{{1,20}}) regions=([0-9]{{1,20}}) "
            r"publication=(Dry|Optical\(true\))", lines[at])
        if not match or not frames[i] < at < end:
            raise ValueError(f"Missing or unready WATER_FRAME for view {i}")
        generation, regions = map(int, match.group(1, 2))
        wet = match[3] == "Optical(true)"
        if (wet != bool(regions) or (expect_water and not wet)
                or (water and water[0]["generation"] != generation)):
            raise ValueError(f"Inconsistent WATER_FRAME for view {i}")
        water.append(dict(index=i, generation=generation, regions=regions, publication=match[3]))
    return water


def _studio_frames(data, views, survey, paths, *, expect_water=False, allow_old_water_log=False):
    """Match the exact validated grid and path before accepting streamed shots."""
    if __package__:
        from .asset_studio_survey import HEADER, LAYERS
    else:
        from asset_studio_survey import HEADER, LAYERS
    with survey.open("rb") as source:
        header = source.read(HEADER.size)
    if len(header) != HEADER.size:
        raise ValueError("Missing ground survey header")
    magic, x, z, pitch, layers, _, _, key, *_ = HEADER.unpack(header)
    if LAYERS.get(magic) != layers or pitch != 16:
        raise ValueError("Unexpected ground survey format")
    expected = f"Loaded ground survey {key:016x} [{x//pitch}, {z//pitch}] from {survey}"
    lines = data.splitlines()
    loaded = [i for i, line in enumerate(lines) if line.startswith("Loaded ground survey ")]
    frames = [i for i, line in enumerate(lines) if line.startswith("TERRAIN_FRAME ")]
    complete = [i for i, line in enumerate(lines) if line.startswith("CAPTURE complete")]
    if (len(loaded) != 1 or lines[loaded[0]] != expected or len(frames) != views
            or len(complete) != 1 or not loaded[0] < frames[0] <= frames[-1] < complete[0]):
        raise ValueError("Expected one matching survey load followed by the requested terrain frames")
    dispatch = path_evidence(data, views) if paths else None
    if not paths:
        control_evidence(data, views)
    terrain = []
    for i, at in enumerate(frames):
        fields = lines[at].split()[1:]
        values = dict(field.split("=", 1) for field in fields)
        # V10 maps use the full landscape or exact reference surface. Both
        # legacy (0) and standard (1) would silently lose this material pass.
        if (len(values) != len(fields) or values.get("index") != str(i)
                or values.get("ready") != "true"
                or values.get("quality") not in ({"2", "3"} if magic == b"RTSVGS10" else {"1", "2", "3"})):
            raise ValueError(f"Missing native survey surface for frame {i}")
        terrain.append(values)
    water = _studio_water(lines, frames, complete[0], expect_water=expect_water,
                          allow_old_water_log=allow_old_water_log)
    return dict(terrain=terrain, water=water, path_dispatch=dispatch, ground_key=f"{key:016x}")


def capture_scene(scene, exe, out, look, route, dimensions, *, hud=False,
                  zone=1, meter=None, survey=None, interval=None, aa="spatial",
                  battle_frames=None, materials=None, water_contact=None,
                  load_snapshot=False, geo_tier=0, replay=None, geo_slice="all",
                  path_tracing=False, linear=False, world_kit=None, studio=False,
                  tree_library=None, tree_needles=None, tree_pines=None, tree_leaves=None,
                  expect_water=False, allow_old_water_log=False):
    """Run one native load per light rig and verify every new PNG.

    With load_snapshot the path is a physical save. It owns its layout,
    roster and camera zone, so do not feed a second setup to the client.
    replay=(ticks, weapon) advances an existing save once per captured
    image. A fresh battle would reset the stored orders and charges.
    """
    if studio and (survey is None or load_snapshot or battle_frames is not None or replay is not None):
        raise ValueError("Studio evidence requires a published scene, survey and paused frames")
    tree_paths = {key: Path(path).resolve(strict=True)
                  for key, path in dict(library=tree_library, needles=tree_needles,
                                        pines=tree_pines, leaves=tree_leaves).items()
                  if path is not None}
    if tree_paths and tree_library is None:
        raise ValueError("Tree atlases require a tree library")
    tree_stamps = _tree_stamps(tree_paths)
    if world_kit is not None:
        world_kit = Path(world_kit).resolve(strict=True)
        kit_stamp = sha256(world_kit.read_bytes()).hexdigest()
    if studio:
        survey = Path(survey).resolve(strict=True)
        if any(not re.fullmatch(r"overview|view-[0-9]{2,}", key) for key in route):
            raise ValueError("Use generated Studio frame names")
    if type(linear) is not bool or (linear and (
            meter is None or dimensions != "1280,720" or len(route) < 2 or
            battle_frames is not None or replay is not None or interval is not None)):
        raise ValueError("Linear readback needs the paused 1280x720 light meter route")
    if type(path_tracing) is not bool or (path_tracing and (battle_frames is not None or replay is not None)):
        raise ValueError("Verified path lighting requires a still camera route")
    if load_snapshot and battle_frames is not None:
        raise ValueError("A physical save cannot be combined with a fresh battle")
    ticks = battle_frames
    if replay is not None:
        if (not load_snapshot or not isinstance(replay, tuple) or len(replay) != 2
                or type(replay[0]) is not int or not 1 <= replay[0] <= 9999
                or replay[1] not in ("shell", "anni", "energy")
                or len(route) != 1 or meter is not None or interval is not None
                or water_contact is not None or geo_tier):
            raise ValueError("A replay needs a save, one camera, 1..9999 ticks and a weapon")
        ticks, weapon = replay
    if type(geo_tier) is not int or geo_tier not in (0, 1, 2):
        raise ValueError("Geological showcase tier must be 0, 1 or 2")
    if geo_slice not in ("all", "top", "mid", "deep") or (geo_slice != "all" and not geo_tier):
        raise ValueError("Geological slice needs a beacon and all, top, mid or deep")
    out.mkdir(parents=True, exist_ok=True)
    # Replays have a fixed simulation step regardless of the capture cap.
    fps, workers = capture_limits(os.environ, battle_frames is None)
    if replay is not None or studio:
        fps, workers = min(15, fps), 1
    env = dict(os.environ, RAYON_NUM_THREADS=str(workers), RTS_VOX_MODEL="mesh")
    env.pop("RTS_VOX_SHADER_DIR", None)
    env.pop("RTS_VOX_METER_LINEAR", None)
    if linear:
        env["RTS_VOX_METER_LINEAR"] = "1"
    env.pop("RTS_VOX_RT_WATER", None)
    env.pop("RTS_VOX_PT", None)
    env.pop("RTS_VOX_PT_STEPS", None)
    env.pop("RTS_VOX_PT_STRIDE", None)
    env.pop("RTS_VOX_PT_SPP", None)
    env.pop("RTS_VOX_WORLD_FOV", None)
    env.pop("RTS_VOX_WORLD_INTERVAL", None)
    env.pop("RTS_VOX_WORLD_INSPECT", None)
    env.pop("RTS_VOX_FX_SHOTS", None)
    if not route or aa not in {"spatial", "temporal"}:
        raise ValueError("Expected a camera and a supported AA mode")
    if water_contact is not None:
        if (len(water_contact) != 4 or water_contact[3] not in ("ring","flux","pair")
                or not all(type(v) is int and 0 <= v <= 16384 for v in water_contact[:3])
                or water_contact[1] == 0 or len(route) < 6
                or battle_frames is not None or meter is not None):
            raise ValueError("Water contact needs X,Y,Z,ring|flux|pair and at least six paused frames")
        if water_contact[3] == "pair":
            pose = next(iter(route.values()))
            if (aa != "spatial" or pose is None or len(route) != 2 * CONTACT_SAMPLES
                    or any(p != pose for p in route.values())):
                raise ValueError("A water pair needs 144 identical cameras and spatial AA")
    if battle_frames is not None:
        if (len(route) != 1 or meter is not None or interval is not None
                or not isinstance(battle_frames, int) or not 1 <= battle_frames <= 9999):
            raise ValueError("Battle film needs one camera and 1..9999 ticks")
        env["RTS_VOX_FX_SHOTS"] = "battle"
    if interval is not None:
        if not (isinstance(interval, int) and 1 <= interval <= 240 and len(route) > 1):
            raise ValueError("A multi-camera route needs an interval in 1..240 frames")
        env["RTS_VOX_WORLD_INTERVAL"] = str(interval)
        env["RTS_VOX_CAPTURE_VERIFY_STATE"] = "1"
    if studio or world_kit is not None or tree_paths:
        env["RTS_VOX_CAPTURE_VERIFY_STATE"] = "1"
    if route == {"zone": None} or (studio and route == {"overview": None}):
        env.pop("RTS_VOX_WORLD_CAMERA", None)
    else:
        env["RTS_VOX_WORLD_CAMERA"] = "|".join(",".join(map(str, c)) for c in route.values())
    log = out / "capture.log"
    print(f"{look} · {len(route)} views · {dimensions} · cap {fps} fps · workers {workers}", flush=True)
    with tempfile.TemporaryDirectory(dir=out) as folder:
        source = (["--load", str(scene)] if load_snapshot else
                  ["--scene", str(scene)])
        if not load_snapshot and zone is not None:
            source.extend(["--zone", str(zone)])
        if world_kit is not None:
            source.extend(["--world-kit", str(world_kit)])
        for key, path in tree_paths.items():
            source.extend([f"--tree-{key}", str(path)])
        if (studio or world_kit is not None or tree_paths) and replay is None:
            source.append("--skip-menu")
        cmd = [str(exe), *source, "--view", "overview",
               "--look", look, "--capture", folder,
               "--window", dimensions, "--profile-background", "--fps-limit", str(fps),
               "--mute", "--compute-workers", str(workers), "--nav-workers", str(workers),
               "--physics-workers", str(workers)]
        if battle_frames is not None:
            cmd.extend(["--ai-vs-ai", "--start-battle", "--frames", str(battle_frames+1)])
        elif replay is not None:
            env["RTS_VOX_CAPTURE_VERIFY_STATE"] = "1"
            cmd.extend(["--skip-menu", "--weapon", weapon, "--frames", str(ticks + 1)])
        else:
            cmd.extend(["--paused", "--frames", "5"])
        if path_tracing:
            env["RTS_VOX_CAPTURE_VERIFY_STATE"] = "1"
            cmd.append("--path-tracing")
        if geo_tier:
            cmd.append("--geo-beacon-demo-t2" if geo_tier == 2 else "--geo-beacon-demo")
            if geo_slice != "all":
                cmd.extend(["--geo-slice", geo_slice])
        if aa != "spatial":
            cmd.extend(["--world-aa", aa])
        if meter is not None:
            cmd.extend(["--light-meter", ",".join(map(str, meter))])
        if water_contact is not None:
            cmd.extend(["--water-contact", ",".join(map(str, water_contact))])
        if survey is not None:
            cmd.extend(["--ground-survey", str(survey)])
        if materials is not None:
            materials = Path(materials).resolve(strict=True)
            stamp = sha256((materials / "candidate.json").read_bytes()).hexdigest()
            cmd.extend(["--ground-materials", str(materials)])
        if not hud:
            cmd.append("--clean-capture")
        # A long route at a low explicit frame cap must fit the supervisor's
        # deadline even without any stalls. Keep its usual limit on short proofs.
        # Match world_bindings::camera_delay (first frame warms up a moving camera).
        route_frames = 12 * len(route) if interval is None else 32 + (len(route) - 1) * interval
        frames = ticks + 1 if ticks is not None else 5 + route_frames
        if frames > 480 * fps:
            run_capture(cmd, env, log, timeout=120 + (frames + fps - 1) // fps)
        else:
            run_capture(cmd, env, log)
        data = log.read_text(encoding="utf-8", errors="replace")
        if "CAPTURE complete" not in data:
            raise RuntimeError(f"Incomplete native capture. See {log}")
        try:
            if world_kit is not None:
                _kit_loaded(data, kit_stamp)
                if sha256(world_kit.read_bytes()).hexdigest() != kit_stamp:
                    raise ValueError("World-kit manifest changed during capture")
            if tree_paths:
                _trees_loaded(data, tree_stamps)
                if _tree_stamps(tree_paths) != tree_stamps:
                    raise ValueError("Tree library or atlas changed during capture")
            if studio:
                evidence = _studio_frames(data, len(route), survey, path_tracing,
                                          expect_water=expect_water, allow_old_water_log=allow_old_water_log)
            elif path_tracing:
                path_evidence(data, len(route))
        except ValueError as exc:
            raise RuntimeError(f"{exc}. See {log}") from exc
        if replay is not None and "CLOCK realtime=false" not in data:
            raise RuntimeError(f"Replay did not advance at fixed simulation steps. See {log}")
        if meter is not None and "LIGHT_METER centre=" not in data:
            raise RuntimeError(f"No light meter in capture. See {log}")
        if water_contact is not None and not contact_logged(data, water_contact):
            raise RuntimeError(f"No water contact in capture. See {log}")
        if survey is not None and "Loaded ground survey " not in data:
            raise RuntimeError(f"Native capture did not load the requested survey. See {log}")
        if materials is not None and f"Loaded earth candidate {stamp}" not in data:
            raise RuntimeError(f"Native capture did not load the requested materials. See {log}")
        files = sorted(Path(folder).glob("*.png"))
        names = list(route) if ticks is None else [f"{i:04}" for i in range(1, ticks+1)]
        if len(files) != len(names):
            raise RuntimeError(f"Expected {len(names)} frames, got {len(files)}. See {log}")
        if studio and [p.name for p in files] != [f"{i:04}.png" for i in range(len(names))]:
            raise RuntimeError(f"Missing or misnumbered native capture. See {log}")
        if ticks is not None and [p.stem for p in files] != names:
            raise RuntimeError(f"Battle did not produce consecutive ticks. See {log}")
        for src in files:
            if png_size(src) != tuple(map(int, dimensions.split(","))):
                raise ValueError(f"Unexpected resolution {png_size(src)} in {src}")
        if linear:
            raw = linear_frames(folder, data, len(files))
            if [f.stem for f in files] != [f"{i:04}" for i in range(len(files))]:
                raise ValueError("Linear light frames and PNGs came from different indices")
            for stage, frames in raw.items():
                for src, name in zip(frames, names, strict=True):
                    src.replace(out / f"{name}.{stage}.rgba16f")
        for src, name in zip(files, names, strict=True):
            src.replace(out / f"{name}.png")
        if studio:
            return evidence
