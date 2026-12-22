"""Compile Phase 4 visual shells using the V9.1 control bakes and frozen foundry bodies.

Run with the asset tools venv. The input config is the original V9 showcase.json.
All texture work is in memory. Geometry and texture checks run before publication.
"""
import argparse
from importlib import import_module
import json
from pathlib import Path
import tempfile

import numpy as np
from PIL import Image

import aaa_bc
from aaa_audit import read_vxm
from aaa_hero_mesh import Sculpt
from aaa_recipe import MODELS
from aaa_surface_v9 import hero_maps
import hero_fx_pack as fx
import vxm2_compile as vx
from vxm2_to_foundry import FOUNDRY, MODELS as KINDS

CONFIG = fx.PROOF.parent/"v9-bespoke-armor/showcase.json"


def geometry(entry, stats, body):
    spec = MODELS[entry["id"]]
    model = Sculpt(Path(entry["baked_dir"])/entry["glb_name"])
    import_module(spec.builder).phase4(model)
    pivot = np.array(spec.physics.bearing)
    p, n, uv, tangent, f, layers, flags = model.arrays(pivot[1])
    dims = tuple(body["frames"][0]["size"])
    mm, split = body["mm"], body["split"]
    scale = stats["scale_m"]
    if dims != tuple(stats["dims"]) or split != stats["turret_y"] or mm != stats["mm"]:
        raise ValueError("Body and control grid disagree")
    origin = np.array([dims[0]/2,split,dims[2]/2])
    error = np.linalg.norm((model.pivot-pivot)*scale)
    if error > 1e-6 or abs(pivot[1]*scale-split*mm/1000) > 1e-6:
        raise ValueError("Turret pivot moved")
    stats.update(pivot_error_m=round(float(error),6), input_tris=len(f),
                 envelope_m=np.round(np.ptp(p,axis=0)*scale,3).tolist())
    grid = np.frombuffer(bytes.fromhex(body["frames"][0]["cells"]), "u1").reshape(dims[::-1]).T
    pos = (p-pivot)*(1000*scale/mm)+origin
    pos = np.clip(pos, 0, np.array(dims)-1e-5)
    pos[abs(pos[:,1]-split)<1e-6,1] = split
    occ, _, vertices, tris = vx.voxelize_and_assign(pos,n,uv,tangent,f,layers,flags,
                                                    dims,split,fixed_grid=grid!=0)
    cells = [(int(x),int(y),int(z),int(grid[x,y,z])) for x,y,z in occ]
    audit = vx.audit_geometry(dims,split,cells,vertices,tris)
    if any(audit[k] for k in ("outside_owner_tris","wrong_layer_tris","degenerate_tris",
                              "cross_turret_y_tris","max_outside_owner_cells")):
        raise ValueError(audit)
    if bool(audit["energy_shield_tris"]) != (spec.id in ("nimbus","behemoth")):
        raise ValueError("Missing or unexpected energy surface")
    stats.update(sliced_verts=len(vertices),sliced_tris=len(tris),audit=audit)
    print(spec.id, len(vertices), len(tris), audit, flush=True)
    return cells, vertices, tris


def build(entry, target, trim):
    folder = Path(entry["baked_dir"])
    stats = json.loads((target/"stats.json").read_text("utf8"))
    body = json.loads((target/"body.json").read_text("utf8"))
    cells, vertices, tris = geometry(entry, stats, body)
    maps = hero_maps(folder,entry["id"],trim)
    print("Encoding registered material maps", flush=True)
    blobs = aaa_bc.encode(maps)
    blobs["emissive"] = vx.encode_qoi(Image.fromarray(maps["emissive"]), channels=3)
    del maps
    with tempfile.TemporaryDirectory() as work:
        candidate = Path(work)/"model.vxm"
        vx.write_vxm2(candidate,stats["mm"],stats["turret_y"],stats["emissive_strength"],1,1,
                      stats["title"],stats["callsign"],blobs["albedo"],blobs["normal"],
                      blobs["orm"],blobs["emissive"],tuple(stats["dims"]),cells,vertices,tris,
                      burned_orm=blobs["burned_orm"])
        stats["vxm_bytes"] = candidate.stat().st_size
        stats["texture_bytes"] = {k:len(v) for k,v in blobs.items()}
        stats["sections"].update(vertices=len(vertices)*48, triangles=len(tris)*16, **stats["texture_bytes"])
        if sum(stats["sections"].values()) != stats["vxm_bytes"]:
            raise ValueError("Section accounting mismatch")
        frame = read_vxm(candidate)["frames"][0]
        if (frame["grid"].tobytes() != bytes.fromhex(body["frames"][0]["cells"]) or
                frame["triangles"] != len(tris) or frame["used"] != len(vertices)):
            raise ValueError("VXM2 readback mismatch")
        print(target.name,stats["vxm_bytes"],stats["texture_bytes"],flush=True)
        (target/"model.vxm").write_bytes(candidate.read_bytes())
    from aaa_hero_export import export
    export(entry, target, stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--sources", type=Path, default=fx.PROOF/"nanobanana")
    parser.add_argument("--export-only", action="store_true", help="Re-export the validated VXM2 surfaces")
    parser.add_argument("heroes", nargs="*", default=list(KINDS))
    args = parser.parse_args()
    entries = {e["id"]:e for e in json.loads(args.config.read_text("utf-8-sig"))}
    trim = fx.source(args.sources,"t3000_trim_sheet.jpg")
    for kind in args.heroes:
        entry = entries[KINDS[kind]]
        if args.export_only:
            from aaa_hero_export import export
            export(entry, FOUNDRY/kind)
        else:
            build(entry, FOUNDRY/kind,trim)


if __name__ == "__main__":
    main()
