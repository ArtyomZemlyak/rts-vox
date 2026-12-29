"""Offline intact-mesh transfer for the Studio canvas. No files from a plan.

Decode only the selected BC mips. Mesh and atlas payloads are deduplicated
independently of physical pitch; the instance supplies extents and quarter-turn.
"""
import base64
from hashlib import sha256
import json
from pathlib import Path
import struct
import sys

if __package__ and str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import numpy as np
import zstandard as zstd
import aaa_bc
from aaa_audit import decode_qoi
from vxm2_compile import read_intact, MAX_VXM_BYTES
from vxm2_to_foundry import read_frames, visual_stats
from studio_models import MODELS

STOCK = ("eclipse", "aegis", "behemoth", "nimbus")
CUSTOM = ("ranger", "scout", "bastion", "stack")
SIDE = 512


def _b64(blob):
    return base64.b64encode(blob).decode("ascii")


def _maps(raw):
    """Zero-copy map slices after read_frames has validated the VXM2 stream."""
    start = 22
    for _ in range(2):
        start += 1+raw[start]
    result = {}
    for name in ("albedo","normal","orm","emissive","burned_orm"):
        length, = struct.unpack_from("<I", raw, start)
        start += 4
        result[name] = memoryview(raw)[start:start+length]
        start += length
    return result


def _mip(name, blob, side):
    # The full BC decoder expands every 4K level. Reuse its block decoder on
    # the exact native mip for the workbench, checking extent before unpacking.
    fmt, _, width, height = struct.unpack_from("<4I", blob, 12)
    if (blob[:12] != aaa_bc.MAGIC or width != height or width not in (2048,4096)
            or fmt != aaa_bc.PROFILE[name][0] or side > width or side < 4 or side & (side-1)):
        raise ValueError(f"unsupported {name} texture")
    level = width.bit_length()-side.bit_length()
    start, count, size = struct.unpack_from("<QQQ",blob,80+level*24)
    if size != side*side or start+count > len(blob) or start < 80+24*width.bit_length():
        raise ValueError("unexpected packed mip extent")
    src = blob[start:start+count]
    if zstd.frame_content_size(src) != size:
        raise ValueError("unexpected compressed mip size")
    raw = zstd.ZstdDecompressor().decompress(src,max_output_size=size,allow_extra_data=False)
    if len(raw) != size:
        raise ValueError("truncated mip")
    blocks = np.frombuffer(raw, "<u8").reshape(-1,2)
    pixels = aaa_bc.decode(blocks, name == "normal")
    return pixels.reshape(side//4, side//4, 4, 4, 3).transpose(0,2,1,3,4).reshape(side,side,3)


def _atlas(blobs, strength, roughness, metallic):
    """4 bytes per texel: RGB565 including AO, RM/glow, tangent XY."""
    base, orm, normal = (_mip(name, blobs[name], SIDE).astype("f")/255
                         for name in ("albedo","orm","normal"))
    if struct.unpack_from(">II",blobs["emissive"],4) != (256,256):
        raise ValueError("expected a 256px emission palette")
    emission = decode_qoi(bytes(blobs["emissive"]))[:,:,:3].astype("f")/255
    emission = emission.repeat(SIDE//256,0).repeat(SIDE//256,1)
    radiance = emission**2.2 * strength
    ao = .38+.62*orm[:,:,0:1]
    color = np.minimum(1, (ao*base**2.2 + radiance)**(1/2.2))
    r,g,b = np.rint(color*[31,63,31]).astype("<u2").transpose(2,0,1)
    rgb = (r << 11) | (g << 5) | b
    rough = np.rint(np.minimum(1,orm[:,:,1]*roughness)*7).astype("u1")
    metal = np.rint(np.minimum(1,orm[:,:,2]*metallic)*7).astype("u1")
    glow = np.rint(np.minimum(1,radiance.max(2)**.45)*3).astype("u1")
    # Piecewise signed response retains shallow relief around neutral.
    slope = normal[:,:,:2]*2-1
    n = (8+np.rint(7*np.sign(slope)*np.sqrt(abs(slope)))).astype("u1")
    packed = np.empty((SIDE,SIDE,4),"u1")
    packed[:,:,0] = rgb & 255
    packed[:,:,1] = rgb >> 8
    packed[:,:,2] = (rough << 5) | (metal << 2) | glow
    packed[:,:,3] = (n[:,:,0] << 4) | n[:,:,1]
    return dict(side=SIDE, pixels=_b64(packed.tobytes()))


def _oct(vectors, maximum):
    """Two-component signed normal representation with a folded lower hemisphere."""
    unit = vectors / np.abs(vectors).sum(axis=1, keepdims=True)
    x,y,z = unit.T
    u = np.where(z>=0, x, np.copysign(1-abs(y), x))
    v = np.where(z>=0, y, np.copysign(1-abs(x), y))
    return np.rint((np.stack((u,v),1)+1)*.5*maximum).astype("u1")


def _indices(indices):
    """Delta/zigzag LEB128, at most 3 bytes per intact vertex reference."""
    delta = np.diff(indices.astype(np.int32).ravel(), prepend=np.int32(0))
    code = (delta << 1) ^ (delta >> 31)
    if np.any(code >= 1 << 21):
        raise ValueError("preview index budget")
    digits = np.stack([code, code >> 7, code >> 14],1)
    use = np.stack([np.ones_like(code,dtype=bool), code>=128, code>=16384],1)
    return ((digits & 127) | ((digits >= 128) << 7))[use].astype("u1").tobytes()


def _mesh(v, t, dims):
    """Position relative to unturned body bounds. One 14-byte record per vertex."""
    if not 0 < len(v) <= 500000 or not 0 < len(t) <= 500000:
        raise ValueError("missing or excessive intact mesh")
    out = np.empty((len(v),14),"u1")
    st = v[:,6:8]
    lo = np.minimum(st.min(0), 0)
    span = np.maximum(st.max(0), 1)-lo
    xyzuv = np.column_stack((v[:,:3]/dims, (st-lo)/span))
    out[:,:10] = np.ascontiguousarray(np.rint(65535*np.clip(xyzuv,0,1)),dtype="<u2").view("u1")
    out[:,10:12] = _oct(v[:,3:6],255)
    out[:,12:14] = _oct(v[:,8:11],127)
    out[:,13] |= (v[:,11] < 0).astype("u1") << 7
    # Stable order within each material. The two shield groups are last.
    counts = np.bincount(t["f"],minlength=4)
    order = np.argsort(t["f"],kind="stable")
    return dict(vertices=_b64(out.tobytes()), indices=_b64(_indices(t["v"][order])),
                counts=counts.tolist(), uv=[*lo.tolist(), *span.tolist()])


def _check_bearing(doc, expected):
    """Preview the neutral pose. GLB must retain both independently moving nodes."""
    meta = doc["extras"]["vxm2"]
    if (meta["split"] != expected["split"]
            or meta["turret_pivot_glb"] != expected["turret_pivot_glb"]):
        raise ValueError("Studio GLB bearing mismatch")
    nodes = {"hull_body": [0, 0, 0]}
    if expected["split"]:
        nodes["turret_body"] = expected["turret_pivot_glb"]
    if [s["name"] for s in doc["scenes"]] != ["Intact", "Damage"]:
        raise ValueError("missing Studio GLB pose")
    for scene in doc["scenes"]:
        roots = [doc["nodes"][i] for i in scene["nodes"]]
        if (len(roots) != len(nodes)
                or {n["name"]: n["translation"] for n in roots} != nodes
                or any(k in n for n in roots for k in ("matrix","scale","rotation","children"))):
            raise ValueError("Studio GLB bearing pose mismatch")


def _custom(folder, key, variant, scale, raw, grid):
    import studio_bodies

    stats = json.loads((folder/"stats.json").read_text("utf8"))
    expected = studio_bodies.identity(key,variant,scale)
    checksum = studio_bodies.grid_sha256(studio_bodies.physics(key, variant))
    expected.update(grid_sha256=checksum, vxm_sha256=sha256(raw).hexdigest(),
                    turret_pivot_glb=studio_bodies.pivot_glb(expected))
    asset = folder/"model.glb"
    with asset.open("rb") as stream:
        header = stream.read(20)
        magic, version, size, length, tag = struct.unpack("<4sIII4s", header)
        if (magic,version,size,tag)!= (b"glTF",2,asset.stat().st_size,b"JSON") or length>4*1024**2:
            raise ValueError("invalid Studio GLB header")
        info = stream.read(length)
        digest = sha256(header)
        digest.update(info)
        for part in iter(lambda:stream.read(1 << 20), b""):
            digest.update(part)
        expected["glb_sha256"] = digest.hexdigest()
    if (any(stats.get(k)!=v for k,v in expected.items()) or sha256(grid).hexdigest()!=checksum
            or raw[8]!=expected["split"] or int.from_bytes(raw[6:8],"little")!=scale*100):
        raise ValueError(f"stale Studio hull {key}/{variant}/{scale}")
    doc = json.loads(info)
    _check_bearing(doc,expected)
    meta = doc["extras"]
    if (doc["scene"] or not meta["intact_scene"] or meta["grid_sha256"]!=checksum
            or meta["vxm_sha256"]!=expected["vxm_sha256"]):
        raise ValueError("GLB not paired with this VXM2")


def _add(result, folder, key, variant, scale, size, stock):
    path = folder/"model.vxm"
    if path.stat().st_size > MAX_VXM_BYTES:
        raise ValueError(f"oversize VXM2: {key}")
    raw = path.read_bytes()
    frame, = frames = read_frames(raw,expected_frames=1)
    mm = int.from_bytes(raw[6:8],"little")
    if (raw[4] != 3 or not frame["intact_tris"] or
            [d*mm for d in frame["dims"]] != [s*100 for s in size]):
        raise ValueError(f"wrong VXM2 dimensions or stream: {key}")
    if stock:
        visual_stats(folder,raw,require_binding=True,frames=frames)
        body = json.loads((folder/"body.json").read_text("utf8"))
        actual, = body["frames"]
        if (actual["size"] != frame["dims"] or body["mm"] != mm or body["split"] != raw[8]
                or bytes.fromhex(actual["cells"]) != frame["grid"]):
            raise ValueError(f"different Foundry body: {key}")
    else:
        _custom(folder,key,variant,scale,raw,frame["grid"])
    offset = len(raw)-8-48*frame["intact_verts"]-14*frame["intact_tris"]
    mesh_id = sha256(memoryview(raw)[offset:]).hexdigest()[:24]
    if mesh_id not in result["meshes"]:
        v,t,end = read_intact(raw,offset,tuple(frame["dims"]),raw[8])
        if end != len(raw):
            raise ValueError("unexpected VXM2 trailer")
        if not stock and set(t["l"]) != ({0,1} if raw[8] else {0}):
            raise ValueError("missing Studio VXM2 bearing layer")
        result["meshes"][mesh_id] = _mesh(v,t,frame["dims"])
    maps = _maps(raw)
    signature = sha256(raw[10:22])
    for name in ("albedo", "normal", "orm", "emissive"):
        signature.update(maps[name])
    atlas_id = signature.hexdigest()[:24]
    if atlas_id not in result["atlases"]:
        result["atlases"][atlas_id] = _atlas(maps,*struct.unpack_from("<3f", raw,10))
    result["models"][f"{key}/{variant}/{scale}"] = [mesh_id,atlas_id]


def attach(data, root, directory=None):
    """Select assets only from the trusted catalog and an explicit CLI directory."""
    base = Path(root)/"data/asset-studio/foundry"
    result = dict(models={}, meshes={}, atlases={})
    sizes = {(e["id"],s["variant"],s["scale"]):s["size"] for e in data["items"] for s in e["models"]}
    for key in STOCK:
        meta = MODELS[key][0]
        _add(result,base/meta["kind"],key,"default",1,sizes[key,"default",1],True)
    if directory is not None:
        directory = Path(directory).resolve(strict=True)
        included = 0
        for key in CUSTOM:
            meta = MODELS[key][0]
            for variant in meta["variants"]:
                for scale in meta["scales"]:
                    folder = directory/key/variant/str(scale)
                    if not folder.exists():
                        continue
                    for filename in ("model.vxm","stats.json","model.glb"):
                        if not (folder/filename).resolve(strict=True).is_relative_to(directory):
                            raise ValueError("Studio body outside the selected directory")
                    _add(result,folder,key,variant,scale,sizes[key,variant,scale],False)
                    included += 1
        if not included:
            raise ValueError("--body-dir has no staged Studio bodies")
    data["bodies"] = result
