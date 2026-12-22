"""Build, verify and atomically publish a Studio VXM2 tank package."""
import argparse
from datetime import datetime, timezone
from importlib import import_module, metadata
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
from uuid import uuid4

from aaa_recipe import MAPS, MODELS, SCHEMA, fingerprint, sha, verify_manifest, tile_record

HERE = Path(__file__).resolve().parent
BASE = Path("D:/rts-vox-aaa-20261219")
STAGES = "preflight geometry uv bake glb compile readback replay capture preview showcase".split()


class Partial(Exception):
    """Stop at a requested authoring boundary without promoting an incomplete package."""


class Run:
    def __init__(self, out, spec, quality, last):
        self.home = Path(out).resolve()/spec.id
        self.home.mkdir(parents=True, exist_ok=True)
        self.id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ-")+uuid4().hex[:8]
        self.path = self.home/(".work-"+self.id)
        self.path.mkdir()
        self.last = last
        self.current = None
        self.data = dict(schema=SCHEMA, id=self.id, quality=quality, stages={},
                         provenance=dict(recipe=spec.manifest(), quality=quality, files={}))
        self.start = time.monotonic()

    def stage(self, name):
        completed = len(self.data["stages"])
        if completed >= len(STAGES) or STAGES[completed] != name:
            raise ValueError(f"Unexpected stage {name}")
        if self.current:
            self.data["stages"][self.current].update(status="ok", seconds=round(time.monotonic()-self.start, 3))
        self.current = None
        if STAGES.index(name) > STAGES.index(self.last):
            raise Partial
        self.start = time.monotonic()
        self.current = name
        self.data["stages"][name] = dict(status="running")
        print(f"[{name}] {self.path}", flush=True)

    def finish(self, error=None):
        stages = self.data["stages"]
        if self.current:
            stages[self.current].update(status="failed" if error else "ok",
                                        seconds=round(time.monotonic()-self.start, 3))
        for name in STAGES:
            stages.setdefault(name, dict(status="skipped", reason="earlier failure" if error else "outside --stages"))
        if error:
            self.data["error"] = str(error)
        complete = not error and all(row["status"] in ("ok", "imported") for row in stages.values())
        provenance = self.data["provenance"]
        provenance["files"] = {p.relative_to(self.path).as_posix():sha(p)
                               for p in sorted(self.path.rglob("*")) if p.is_file()}
        self.data.update(complete=complete, key=fingerprint(provenance))
        (self.path/"manifest.json").write_text(json.dumps(self.data, indent=2, allow_nan=False), encoding="utf8")
        if complete:
            verify_manifest(self.path)
            dest = self.home/self.id
            self.path.rename(dest)
            self.path = dest
            pointer = self.home/(self.id+".tmp")
            pointer.write_text(self.id+"\n", encoding="utf8")
            pointer.replace(self.home/"CURRENT")
        print(self.path, flush=True)
        return self.path


def compile_recipe(root, spec, size, reference_glb=None):
    from PIL import Image
    from vxm2_compile import compile_model
    physics, baked = spec.physics, Path(root)/"baked"
    x,y,z = physics.bearing
    maps = {key:baked/(key+".png") for key in MAPS}
    with Image.open(maps["emissive"]) as image:
        emission = image.width
    if emission not in (size,spec.emissive_size):
        raise ValueError("Unexpected emissive resolution")
    override = import_module(spec.builder).assign if physics.bore == "port" else None
    return compile_model(glb=baked/spec.glb, out=Path(root)/"studio", **maps, tex_size=size,
                         reference_glb=reference_glb,
                         emissive_size=emission, title=spec.title, callsign=spec.callsign,
                         target_length=physics.length, mm=physics.mm, turret_y_glb=y, turret_pivot_x=x,
                         turret_pivot_z=z, authored_metres=physics.scale == "authored_metres",
                         role_override=override, emissive_strength=spec.emission, impact_at=physics.impact_at)


def execute(cmd, root, log, *, model="mesh", trace_pbr=False):
    opts = {}
    if os.name == "nt":
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = subprocess.SW_HIDE
        opts["startupinfo"] = si
    env = dict(os.environ, RAYON_NUM_THREADS="2", RTS_VOX_MODEL=model)
    if trace_pbr:
        env["RTS_VOX_PBR_TRACE"] = "1"
    result = subprocess.run(cmd, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            env=env,
                            timeout=240, **opts)
    text = result.stdout.decode("utf8", "replace")
    (root/log).write_text(text, encoding="utf8")
    if result.returncode:
        raise RuntimeError(f"{cmd[0]} exited {result.returncode} (see {log})")
    return text


def build(args, run):
    from PIL import Image
    from aaa_audit import audit_package, check_matched, check_survival
    spec, root = MODELS[args.model], run.path
    size = {"draft":1024, "final":2048, "pilot":4096, "v8":4096}[args.quality]
    provenance = run.data["provenance"]
    run.stage("preflight")
    provenance.update(python=sys.version, jobs=args.jobs,
                      packages={k:metadata.version(k) for k in ("numpy","scipy","Pillow")},
                      scripts={p.name:sha(p) for p in [*HERE.glob("aaa_*.py"), HERE/"vxm2_compile.py",
                                                      HERE/"mesh_to_studio.py", HERE/"image-preview.py"]})
    blast = args.bin_dir.resolve()/"blast.exe"
    fixture = args.bin_dir.resolve()/"examples/studio-destruction.exe"
    if STAGES.index(run.last) >= STAGES.index("replay"):
        provenance["binaries"] = {p.name:sha(p) for p in (fixture,blast)}
    if run.last == "showcase":
        provenance["web"] = {k:sha(args.web_root/"node_modules"/k/"package.json") for k in ("three","esbuild")}
    baked = root/"baked"
    surface = None
    if args.surface == "v9":
        from aaa_sources import preflight
        surface = preflight(args.surface_root, spec.id, root)
        provenance["surface"] = surface
    if args.from_samples:
        from aaa_blender_kit import embed_maps
        from aaa_surface_v9 import resolve
        source = args.from_samples.resolve()
        cached = verify_manifest(source)
        old = cached["provenance"]
        if (cached["quality"] != args.quality or old.get("surface") != surface
                or cached["stages"]["glb"]["status"] != "skipped"
                or cached["stages"]["bake"]["status"] != "ok"
                or any(old["scripts"][k] != provenance["scripts"][k] for k in
                       ("aaa_blender_kit.py", "aaa_uv.py", "aaa_materials.py", "aaa_panels.py",
                        "aaa_recipe.py", spec.builder+".py"))):
            raise ValueError("Incompatible V9 sample cache")
        for name in spec.sources:
            if old["sources"][name]["sha"] != sha(args.textures/name):
                raise ValueError(f"V9 bake source changed: {name}")
        provenance["sample_cache"] = dict(key=cached["key"], path=str(source))
        for key in ("blender", "backend", "devices", "sources"):
            provenance[key] = old[key]
        for step in ("geometry", "uv", "bake"):
            run.stage(step)
        shutil.copytree(source/"baked", baked)
        run.stage("glb")
        for step in ("geometry", "uv", "bake"):
            run.data["stages"][step].update(status="imported", reason=cached["key"])
        provenance["materials"] = json.loads((baked/"materials.json").read_text(encoding="utf8"))
        paths = resolve(baked, size, spec.emissive_size, surface)
        embed_maps(baked/spec.glb, paths)
    elif args.from_baked:
        from aaa_blender_kit import embed_maps, correct_export_tangents
        sources = [args.from_baked/f for f in [spec.glb, *(k+".png" for k in MAPS)]]
        provenance["sources"] = {p.name:sha(p) for p in sources}
        run.stage("geometry")
        baked.mkdir()
        for p in sources:
            shutil.copyfile(p,baked/p.name)
        for key in ("layout.json","bake.json","materials.json"):
            p = args.from_baked/key
            if p.is_file():
                provenance["sources"][key] = sha(p)
                shutil.copyfile(p,baked/key)
        with Image.open(baked/"albedo.png") as im:
            if im.size != (size,size):
                raise ValueError("--quality does not match imported atlas")
        for stage in ("geometry","uv","bake"):
            run.data["stages"][stage] = dict(status="imported", reason=str(args.from_baked))
        run.current = None
        run.stage("glb")
        provenance["corrected_tangents"] = correct_export_tangents(baked/spec.glb)
        embed_maps(baked/spec.glb, {k:baked/(k+".png") for k in MAPS})
    else:
        import aaa_blender_kit as kit
        import bpy
        textures = args.textures.resolve()
        provenance["sources"] = {}
        for file in spec.sources:
            with Image.open(textures/file) as im:
                provenance["sources"][file] = tile_record(textures/file, im.size)
                im.verify()
        kit.reset_scene()
        prefs = bpy.context.preferences.addons["cycles"].preferences
        gpus = [d.name for d in prefs.devices if d.use and d.type == prefs.compute_device_type]
        provenance.update(blender=bpy.app.version_string, backend=prefs.compute_device_type, devices=gpus)
        if not gpus or prefs.compute_device_type != "OPTIX" or (args.gpu and not any(args.gpu in d for d in gpus)):
            raise RuntimeError(f"OptiX device unavailable, detected {gpus}")
        run.stage("geometry")
        builder = import_module(spec.builder)
        opts = dict(stage=run.stage, jobs=args.jobs, emissive_size=spec.emissive_size, surface=surface)
        if spec.id == "eclipse_t1":
            builder.bake(root, textures, size, **opts)
        elif spec.id == "aegis_vortex_t1":
            builder.build(root, textures, size, run_compile=False, **opts)
        else:
            getattr(builder, "build_"+spec.id)(size, False, out=root, textures=textures, **opts)
        provenance["materials"] = json.loads((baked/"materials.json").read_text(encoding="utf8"))
    run.stage("compile")
    if args.reference_glb:
        provenance["weld_reference"] = sha(args.reference_glb)
    compile_recipe(root, spec, size, args.reference_glb)
    run.stage("readback")
    run.data["audit"] = audit_package(root, spec)
    (root/"audit.json").write_text(json.dumps(run.data["audit"], indent=2), encoding="utf8")
    if surface:
        from aaa_measure import compare_package, validate_v9
        measured = compare_package(root,spec.id)
        (root/"panel-metrics.json").write_text(json.dumps(measured,indent=2),encoding="utf8")
        validate_v9(measured,run.data["audit"])
    run.stage("replay")
    studio = root/"studio"
    for name in ("scene","impact"):
        execute([fixture,studio/(name+".ron"),root/("snap-"+name)], root, name+"-replay.log")
    if args.expect_survival:
        survival = execute([fixture, studio/"impact.ron", root/"snap-survival", "--expect-survival"],
                           root, "survival-replay.log")
    run.stage("capture")
    captures = {}
    snap = root/"snap-impact"
    zoom = "0.66" if spec.id.endswith("_t1") else "0.96"
    views = [("clean",None), ("rear",None), ("rot90",None), ("cells",None),
             ("break","break"), ("after6","after-6"), ("after180","after-180")]
    if not spec.id.endswith("_t1"):
        views.append(("scene_break","break"))
    if args.expect_survival:
        views.append(("survival", "survival"))
    for slot, state in views:
        folder = root/"captures"/("showcase" if slot == "clean" else slot)
        folder.parent.mkdir(exist_ok=True)
        cmd = [blast,"--profile-background","--window","1600,900","--fps-limit","200",
               "--compute-workers","2","--physics-workers","2","--nav-workers","2",
               "--studio",studio,"--view","exposed","--shots",folder]
        if surface:
            cmd.extend(["--look", "golden"])
        if slot == "rot90":
            cmd.extend(["--start-battle","--range",studio/"rot90.ron","--zoom",
                        "1.28" if spec.id.endswith("_t1") else "1.62","--frames","65"])
        else:
            if slot == "rear":
                cmd.extend(["--range",studio/"rear.ron"])
            # Keep break evidence registered to the Stage 1 camera.
            distance = ("0.60" if spec.id.endswith("_t1") else "0.87") if state else zoom
            cmd.extend(["--zoom",distance,"--paused","--frames","8"])
        if state:
            source = {"scene_break":root/"snap-scene", "survival":root/"snap-survival"}.get(slot, snap)
            cmd.extend(["--load",source/(state+".bin")])
        mode = "voxels" if slot == "cells" else "mesh"
        log = execute(cmd, root, slot+".log", model=mode, trace_pbr=slot == "survival")
        check_matched(log, 2 if slot == "rot90" else 1)
        if slot == "survival":
            stats = json.loads((studio/"stats.json").read_text(encoding="utf8"))
            provenance["survival"] = check_survival(survival, log, stats["cells"], stats["roles"]["core"])
        captures[slot] = folder/("01-aim.png" if slot == "rot90" else "0000.png")
        provenance.setdefault("capture_modes", {})[slot] = mode
        provenance.setdefault("captures", {})[slot] = [str(x).replace(str(root),".") for x in cmd]
    run.stage("preview")
    execute([sys.executable,"-B",HERE/"image-preview.py",*captures.values(),"--max-dimension","1600"],
            root,"preview.log")
    run.stage("showcase")
    from aaa_showcase_html import build_showcase
    slots = {k:p.with_suffix(".preview.jpg").relative_to(root).as_posix() for k,p in captures.items()}
    run.data["slots"] = slots
    build_showcase([dict(id=spec.id,title=spec.title,subtitle=spec.callsign,baked_dir=baked,
                         studio_dir=studio,glb_name=spec.glb,slots={k:root/v for k,v in slots.items()})],
                   root/"showcase.html", args.web_root)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", choices=MODELS)
    parser.add_argument("--out", type=Path, default=BASE/"photoreal-v7/runs")
    parser.add_argument("--quality", choices=("draft","final","pilot","v8"), default="draft")
    parser.add_argument("--stages", default="all", help="all, inspect, or comma-separated targets with dependencies")
    parser.add_argument("--jobs", type=int, choices=range(1,5), default=2)
    parser.add_argument("--gpu", help="Required OptiX device name substring")
    parser.add_argument("--reference-glb", type=Path, help="Lock cut geometry to an identical authored mesh")
    parser.add_argument("--expect-survival", action="store_true",
                        help="Require a live breach and unpowered VXM2 debris during replay/capture")
    parser.add_argument("--textures", type=Path, default=BASE/"textures")
    parser.add_argument("--web-root", type=Path, default=BASE/"astra-review/web")
    parser.add_argument("--bin-dir", type=Path, default=Path(os.getenv("CARGO_TARGET_DIR","target"))/"sim-test")
    parser.add_argument("--from-baked", type=Path, help="Reuse an existing GLB and PNGs in a new run")
    parser.add_argument("--surface", choices=("v8", "v9"), default="v8")
    parser.add_argument("--surface-root", type=Path, help="Directory containing the nine original JPEG sheets")
    parser.add_argument("--from-samples", type=Path, help="Verified V9 --stages bake run directory")
    args = parser.parse_args()
    if args.surface == "v9":
        if args.quality != "v8" or not args.surface_root or args.from_baked:
            parser.error("V9 requires --quality v8, --surface-root and fresh or verified V9 samples")
    elif args.surface_root or args.from_samples:
        parser.error("--surface-root and --from-samples require --surface v9")
    spec = MODELS[args.model]
    if args.stages == "inspect":
        from aaa_audit import audit_package
        home = args.out/spec.id
        root = (home/(home/"CURRENT").read_text().strip()).resolve()
        if root.parent != home.resolve():
            raise ValueError("Invalid CURRENT path")
        manifest = verify_manifest(root)
        if not manifest["complete"] or manifest["id"] != root.name or manifest["provenance"]["recipe"]["id"] != spec.id:
            raise ValueError("CURRENT does not point to a complete run for this recipe")
        print(json.dumps(audit_package(root,spec), indent=2))
        return
    requested = STAGES if args.stages == "all" else args.stages.split(",")
    if set(requested)-set(STAGES):
        parser.error("Choose stages from "+", ".join(STAGES))
    run = Run(args.out,spec,args.quality,max(requested,key=STAGES.index))
    try:
        build(args,run)
    except Partial:
        pass
    except Exception as exc:
        run.finish(exc)
        raise RuntimeError(f"Stage {run.current} failed: {exc}") from exc
    run.finish()


if __name__ == "__main__":
    main()
