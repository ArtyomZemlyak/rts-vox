"""Build Studio library hulls into a staging directory. No catalog writes.

    python -B scripts/studio_bodies.py --id ranger --variant kinetic --scale 1 --out DIR
    python -B scripts/studio_bodies.py --all --out DIR

Output is DIR/<id>/<variant>/<scale>/{model.vxm,model.glb,stats.json}. The
build() API accepts a final leaf instead. One geometry pass serves both scales.
"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

# Foundry's Python modules import each other by script name, including lazy
# imports in the compiler, GLB verifier and BC codec. Support unittest -m too.
if __package__ and str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))

from studio_models import MODELS, source

KEYS = ("ranger", "scout", "bastion", "stack")
KINDS = {"unit": "Tank", "building": "Base"}
SCHEMA = "studio-body/1"


def identity(key, variant, scale):
    if key not in KEYS:
        raise ValueError(f"unknown Studio hull {key!r}")
    card = MODELS[key][0]
    if variant not in card["variants"] or type(scale) is not int or scale not in card["scales"]:
        raise ValueError(f"invalid hull variant or scale {key}/{variant}/{scale}")
    split = source(key, variant).get("rotating_at", 0)
    return dict(schema=SCHEMA, id=key, variant=variant, scale=scale,
                kind=KINDS[card["type"]], mm=100*scale, split=split)


def pivot_glb(record):
    """Translation is in metres. Local X and Z already use the floor centre."""
    return [0., record["split"]*record["mm"]/1000., 0.]


def physics(key, variant):
    """Use the ordered studio recipe, including last-write role/finish changes."""
    import asset_studio_cuboids as cuboids
    import numpy as np

    identity(key, variant, 1)
    obj = source(key, variant)
    parts = [dict(min=p["min"], max=p["max"], role=p["role"], finish=p["material"])
             for p in obj["parts"]]
    dims = tuple(obj["size"])
    raw, _ = cuboids.encode(cuboids.volume_of(parts), dims, {})
    grid = np.frombuffer(raw, "u1").reshape(dims[::-1]).T
    if not 0 < np.count_nonzero(grid) < 65535:
        raise ValueError("invalid single-frame occupancy")
    return grid


def grid_sha256(grid):
    return sha256(grid.T.tobytes()).hexdigest()


def geometry(key, variant, grid):
    """Freeze the unturned physical grid before slicing. Never infer occupancy."""
    import numpy as np
    import vxm2_compile as vx
    from aaa_fleet_mesh import fracture_liner
    from studio_body_art import sculpt

    dims = grid.shape
    split = identity(key, variant, 1)["split"]
    expected = {0, 1} if split else {0}
    arrays = sculpt(key, variant, dims)
    p, normal, uv, tangent, faces, layers, flags = arrays
    if set(layers) != expected or not np.isfinite(p).all() or np.any(uv < 0) or np.any(uv > 1):
        raise ValueError("incorrect layer or UV range")
    if split:
        # No shared vertices at the race. Cutting a connected face here
        # would leave an open edge as soon as the two frames diverge.
        if p[faces[layers==0],1].max() >= split or p[faces[layers==1],1].min() <= split:
            raise ValueError("unsealed Studio turret bearing")
    intact = vx.intact_block(p, normal, uv, tangent, faces, flags, dims, split)
    iv, it, end = vx.read_intact(intact, 0, dims, split)
    if end != len(intact) or set(it["l"]) != expected:
        raise ValueError("empty or invalid intact stream")
    occ, _, verts, tris = vx.voxelize_and_assign(*arrays, dims, split, fixed_grid=grid != 0)
    if len(occ) != np.count_nonzero(grid) or not grid[tuple(occ.T)].all():
        raise ValueError("clipping changed physical matter")
    cut = len(tris)
    verts, tris = fracture_liner(occ, grid, p, faces, uv, flags, split, verts, tris, compact=True)
    cells = [(*map(int,q), int(grid[tuple(q)])) for q in occ]
    audit = vx.audit_geometry(dims, split, cells, verts, tris)
    if (not cut or len(tris) <= cut or len(verts) > vx.MAX_VERTS or len(tris) > vx.MAX_TRIS
            or any(audit[k] for k in ("outside_owner_tris","max_outside_owner_cells",
                                      "degenerate_tris","wrong_layer_tris","cross_turret_y_tris"))
            or set(it["f"]) != {t[-1] for t in tris}
            or {t[4] for t in tris[:cut]} != expected
            or not audit["team_tint_tris"] or audit["energy_shield_tris"]):
        raise ValueError(f"bad Studio shell {key}/{variant}: {audit}")
    stats = dict(size=list(dims), grid_sha256=grid_sha256(grid), cells=len(cells), frames=1,
                 input_tris=len(faces), intact_verts=len(iv), intact_tris=len(it),
                 sliced_verts=len(verts), sliced_tris=len(tris), liner_tris=len(tris)-cut,
                 audit=audit)
    return vx.MeshFrame(dims, cells, verts, tris, intact), stats


def encode_finish(key):
    import aaa_bc
    import vxm2_compile as vx
    from PIL import Image
    from studio_body_surface import surfaces

    maps = surfaces(key)
    blobs = aaa_bc.encode(maps, side=2048)
    blobs["emissive"] = vx.encode_qoi(Image.fromarray(maps["emissive"]), channels=3)
    return blobs


def _read(path, stats):
    """Independent reader checks the serialized owner table, basis and material points."""
    from aaa_audit import read_vxm

    data = read_vxm(path, include_mesh=True)
    if (data["version"] != 3 or data["mm"] != stats["mm"] or data["split"] != stats["split"]
            or len(data["frames"]) != 1):
        raise ValueError("unexpected VXM2 frame header")
    frame = data["frames"][0]
    layers = {0, 1} if data["split"] else {0}
    if (list(frame["grid"].shape[::-1]) != stats["size"]
            or set(frame["intact_triangles"]["l"]) != layers
            or set(frame["mesh_triangles"]["l"]) != layers
            or grid_sha256(frame["grid"].T) != stats["grid_sha256"]
            or frame["mixed_w"] or frame["geometry"]["max_outside_owner_cells"]
            or frame["used"] != stats["sliced_verts"]
            or frame["triangles"] != stats["sliced_tris"]
            or frame["intact_tris"] != stats["intact_tris"]):
        raise ValueError("Studio VXM2 readback mismatch")
    return data


def _streams(data, size):
    import numpy as np

    frame = data["frames"][0]
    for name in ("intact", "mesh"):
        vertices = frame[name+"_vertices"].copy()
        # GLB is in metres with its origin at the centre of the physical floor.
        # VXM2 remains in unrotated cells relative to the minimum corner.
        pivot = np.array((size[0]/2,0.,size[2]/2))
        vertices[:,:3] = (vertices[:,:3].astype(float)-pivot)*(data["mm"]/1000.)
        yield vertices, frame[name+"_triangles"]


def _publish(key, variant, scale, out, frame, measures, blobs):
    import vxm2_compile as vx
    from aaa_fleet_p10a import check_glb
    from aaa_hero_export import glb

    record = {**identity(key, variant, scale), **measures}
    record["turret_pivot_glb"] = pivot_glb(record)
    out = Path(out)
    if out.exists():
        raise FileExistsError(f"expected fresh output directory {out}")
    out.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=out.parent, prefix=".studio-body-") as scratch:
        stage = Path(scratch)/"publish"
        stage.mkdir()
        pack, asset = stage/"model.vxm", stage/"model.glb"
        vx.write_vxm2_frames(pack, record["mm"], record["split"], 1., 1., 1., key.title(), variant.title(),
                             blobs["albedo"], blobs["normal"], blobs["orm"], blobs["emissive"],
                             [frame], burned_orm=blobs["burned_orm"])
        data = _read(pack, record)
        intact, sliced = _streams(data, record["size"])
        record.update(vxm_sha256=sha256(pack.read_bytes()).hexdigest(),
                      vxm_bytes=pack.stat().st_size, tex_size=2048, version=3,
                      map_sizes={k:len(v) for k,v in data["maps"].items()},
                      clipped_sha256=data["frames"][0]["clipped_sha"])
        # The preview consumes decoded BC maps, including their block compression.
        raw = glb(*sliced, data["maps"], [], record,
                  dict(vxm_sha256=record["vxm_sha256"], grid_sha256=record["grid_sha256"]),
                  intact=intact)
        asset.write_bytes(raw)
        _, _, error = check_glb(asset, intact, sliced, record)
        if error:
            raise ValueError("GLB origin drift")
        record.update(glb_sha256=sha256(raw).hexdigest(), glb_bytes=len(raw))
        (stage/"stats.json").write_text(json.dumps(record, indent=2, allow_nan=False)+"\n",
                                        encoding="utf-8")
        stage.rename(out)
    return record


def build(key, variant, scale, out):
    """Publish one fresh leaf. The source and live registries are read-only."""
    identity(key, variant, scale)
    if Path(out).exists():
        raise FileExistsError(out)
    frame, measures = geometry(key, variant, physics(key, variant))
    return _publish(key, variant, scale, out, frame, measures, encode_finish(key))


def verify(out):
    """Check a staged leaf against the current Studio source and both GLB scenes."""
    from aaa_fleet_p10a import check_glb

    out = Path(out)
    record = json.loads((out/"stats.json").read_text(encoding="utf-8"))
    key, variant, scale = record["id"], record["variant"], record["scale"]
    expected = identity(key, variant, scale)
    grid = physics(key, variant)
    expected.update(size=list(grid.shape), grid_sha256=grid_sha256(grid),
                    turret_pivot_glb=pivot_glb(expected))
    for ext in ("vxm","glb"):
        expected[ext+"_sha256"] = sha256((out/("model."+ext)).read_bytes()).hexdigest()
    if any(record[k] != v for k,v in expected.items()):
        raise ValueError("physical template or published artifact changed")
    data = _read(out/"model.vxm", record)
    intact, sliced = _streams(data, record["size"])
    doc, _, error = check_glb(out/"model.glb", intact, sliced, record)
    meta = doc["extras"]
    if (error or meta["vxm_sha256"] != record["vxm_sha256"]
            or meta["grid_sha256"] != record["grid_sha256"]
            or meta["vxm2"]["split"] != record["split"]
            or meta["vxm2"]["turret_pivot_glb"] != record["turret_pivot_glb"]):
        raise ValueError("wrong Studio preview")
    return record


def main(argv=None):
    parser = ArgumentParser(description=__doc__)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--id", choices=KEYS)
    choice.add_argument("--all", action="store_true")
    choice.add_argument("--verify", type=Path, metavar="LEAF")
    parser.add_argument("--variant", action="append", help="repeat for a subset of --id")
    parser.add_argument("--scale", type=int, choices=(1,2), action="append")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args(argv)
    if args.verify:
        if args.out or args.variant or args.scale:
            parser.error("--verify only takes a leaf directory")
        row = verify(args.verify)
        print("verified", row["id"], row["variant"], row["scale"], row["grid_sha256"])
        return
    if not args.out or (args.variant and not args.id):
        parser.error("provide --out and select --id for variant filters")
    for key in KEYS if args.all else (args.id,):
        card = MODELS[key][0]
        variants = tuple(dict.fromkeys(args.variant or card["variants"]))
        scales = tuple(dict.fromkeys(args.scale or card["scales"]))
        for variant in variants:
            for scale in scales:
                identity(key, variant, scale)
                leaf = args.out/key/variant/str(scale)
                if leaf.exists():
                    parser.error(f"output already exists: {leaf}")
        blobs = encode_finish(key)
        for variant in variants:
            print("sculpt", key, variant, flush=True)
            frame, stats = geometry(key, variant, physics(key, variant))
            for scale in scales:
                leaf = args.out/key/variant/str(scale)
                row = _publish(key, variant, scale, leaf, frame, stats, blobs)
                print(leaf, row["intact_tris"], row["sliced_tris"], row["vxm_bytes"], flush=True)
            del frame


if __name__ == "__main__":
    main()
