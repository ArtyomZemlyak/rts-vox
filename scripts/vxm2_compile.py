"""Universal VXM2 compiler: arbitrary textured 3D GLB + PBR maps -> voxel physics + VXM2 pack.

Supports ANY smooth/hard-surface triangulated mesh (Blender, C++, Python) while preserving
100% deterministic voxel destruction (`scene.ron` / `duel.ron`), exact turret bearing pivot
alignment, unconditional per-voxel triangle slicing with Gram-Schmidt orthonormal MikkTSpace
tangents, canonical finish codes and `team_tint` faction accents.

V1 stores four length-prefixed QOI slots. With all three 2048 or 4096 maps and a
256 emissive palette, v2 writes KTX2/Zstd BC7 sRGB, BC5 XY and BC7 ORM,
then QOI emission and an extra half-size BC7 burned ORM slot. Both versions use
the same physical frames and vertex/triangle streams. V3 appends intact
meshes after all v2 frames, split only at the turret bearing.

Run with the project's tools venv:
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/vxm2_compile.py \
        --glb <mesh.glb> \
        --albedo <albedo.png> --normal <normal.png> --orm <orm.png> --emissive <emissive.png> \
        --out <out_dir> --title "T-3000 BEHEMOTH" --callsign "BHM-3K" \
        --mm 200 --turret-y-glb 1.84 --turret-pivot-x -0.28 --emissive-strength 6.5
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import math
from pathlib import Path
import struct
import sys

import numpy as np
from PIL import Image

VXM2_MAGIC = b"VXM2"
QOI_MAGIC = b"qoif"
QOI_END = bytes([0, 0, 0, 0, 0, 0, 0, 1])

# Canonical voxel roles matching crates/voxel/src/unit.rs
ROLE_ARMOUR = 1
ROLE_CORE = 2
ROLE_ENGINE = 3
ROLE_WEAPON = 4
ROLE_SENSOR = 5

# Canonical voxel finish codes matching crates/voxel/src/unit.rs:211-235
FINISH_PLATE = 1
FINISH_GUN = 2
FINISH_OPTIC = 3
FINISH_RUBBER = 4
FINISH_CORE = 5
FINISH_STEEL = 6

TEAM_TINT_FLAG = 1
ENERGY_SHIELD_FLAG = 2


def surface_flags(node, mesh, material):
    names = [obj.get("name", "").lower() for obj in (node, mesh, material)]
    flags = TEAM_TINT_FLAG if any("team" in name for name in names) else 0
    if any(tag in name for name in names
           for tag in ("shield_dome", "forcefield_dome", "energy_dome")):
        flags |= ENERGY_SHIELD_FLAG
    return flags

# Engine & Studio hard limits (crates/modding/src/range.rs + crates/render/src/model/pbr_mesh.rs)
ALLOWED_MM = (100, 200, 250, 300, 400, 500)
MAX_DIM = 128
MAX_VOLUME = 96**3  # 884,736 cells
MAX_VERTS = 500_000
MAX_TRIS = 500_000
# Preserve the Studio single-mesh limits above. Rust budgets each of the
# sliced and intact streams independently across all articulated frames.
MAX_PACK_VERTS = 750_000
MAX_PACK_TRIS = 750_000
MAX_TOTAL_TEX_PIXELS = 4 * 2048 * 2048  # 16,777,216 pixels total across all 4 maps
MAX_VXM_BYTES = 64 * 1024 * 1024
MAX_EMISSIVE_STRENGTH = 24.0

TURRET_TOKENS = (
    "turret",
    "cannon",
    "railgun",
    "barrel",
    "mantlet",
    "shield",
    "vls",
    "optic",
    "mast",
    "bustle",
    "cupola",
)


def _validate_label(label: str, field: str) -> bytes:
    """Validate display label by character count (<= 24 chars, printable) without corrupting UTF-8."""
    if not isinstance(label, str) or not label.strip():
        raise ValueError(f"{field} must be a non-empty string")
    if len(label) > 24:
        raise ValueError(f"{field} '{label}' exceeds 24 characters ({len(label)})")
    if any(ord(ch) < 32 or not ch.isprintable() for ch in label):
        raise ValueError(f"{field} '{label}' contains non-printable/control characters")
    raw = label.encode("utf-8")
    if len(raw) > 255:
        raise ValueError(f"{field} UTF-8 byte length {len(raw)} exceeds 255")
    return raw


def _srgb_to_linear_arr(u8: np.ndarray) -> np.ndarray:
    x = u8.astype(np.float32) / 255.0
    return np.where(x <= 0.04045, x / 12.92, np.power((x + 0.055) / 1.055, 2.4))


def _linear_to_srgb_arr(lin: np.ndarray) -> np.ndarray:
    c = np.clip(lin, 0.0, 1.0)
    s = np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(np.maximum(c, 1e-12), 1.0 / 2.4) - 0.055)
    return np.clip(np.round(s * 255.0), 0.0, 255.0).astype(np.uint8)


def _resample_image(img: Image.Image, side: int, channels: int, mode: str) -> np.ndarray:
    """Resample texture in its physically correct space (`srgb`, `linear`, or `normal`)."""
    im = img.convert("RGBA" if channels == 4 else "RGB")
    if im.width == side and im.height == side:
        return np.asarray(im, dtype=np.uint8)

    if mode == "linear":
        im = im.resize((side, side), Image.Resampling.LANCZOS)
        return np.asarray(im, dtype=np.uint8)

    arr = np.asarray(im, dtype=np.uint8)
    if mode == "srgb":
        lin = _srgb_to_linear_arr(arr[..., :3])
        out_lin = np.empty((side, side, 3), dtype=np.float32)
        for c in range(3):
            ch_im = Image.fromarray(lin[..., c], mode="F").resize((side, side), Image.Resampling.LANCZOS)
            out_lin[..., c] = np.asarray(ch_im, dtype=np.float32)
        rgb = _linear_to_srgb_arr(out_lin)
        if channels == 4:
            a_im = Image.fromarray(arr[..., 3], mode="L").resize((side, side), Image.Resampling.LANCZOS)
            out = np.empty((side, side, 4), dtype=np.uint8)
            out[..., :3] = rgb
            out[..., 3] = np.asarray(a_im, dtype=np.uint8)
            return out
        return rgb

    if mode == "normal":
        vec = arr[..., :3].astype(np.float32) / 127.5 - 1.0
        out_v = np.empty((side, side, 3), dtype=np.float32)
        for c in range(3):
            ch_im = Image.fromarray(vec[..., c], mode="F").resize((side, side), Image.Resampling.LANCZOS)
            out_v[..., c] = np.asarray(ch_im, dtype=np.float32)
        lens = np.linalg.norm(out_v, axis=-1, keepdims=True)
        out_v = np.where(lens > 1e-6, out_v / np.maximum(lens, 1e-6), np.array([0.0, 0.0, 1.0], dtype=np.float32))
        rgb = np.clip(np.round((out_v + 1.0) * 127.5), 0.0, 255.0).astype(np.uint8)
        if channels == 4:
            out = np.empty((side, side, 4), dtype=np.uint8)
            out[..., :3] = rgb
            out[..., 3] = 255
            return out
        return rgb

    raise ValueError(f"Unknown resampling mode: {mode}")


def encode_qoi(
    img: Image.Image,
    target_size: int | None = None,
    channels: int = 4,
    mode: str = "srgb",
) -> bytes:
    """Pure-Python+NumPy lossless QOI encoder with space-aware resampling."""
    w, h = img.size
    if target_size is not None:
        side = target_size
    elif w != h or (w & (w - 1)) != 0 or not (16 <= w <= 4096):
        side = 1 << int(round(math.log2(max(16, min(4096, max(w, h))))))
    else:
        side = w

    if (side & (side - 1)) != 0 or not (16 <= side <= 4096):
        raise ValueError(f"Texture side {side} must be a power of two in [16, 4096]")

    arr = _resample_image(img, side, channels, mode)
    w = h = side
    if channels == 3:
        rgba = np.empty((h, w, 4), dtype=np.uint8)
        rgba[..., :3] = arr
        rgba[..., 3] = 255
    else:
        rgba = arr
    flat = rgba.reshape(-1, 4)

    out = bytearray()
    out += QOI_MAGIC
    out += struct.pack(">IIBB", w, h, channels, 0)

    raw = flat.tobytes()
    n_px = flat.shape[0]
    index = [0] * 64
    prev_r, prev_g, prev_b, prev_a = 0, 0, 0, 255
    run = 0
    append = out.append
    extend = out.extend

    for i in range(0, n_px * 4, 4):
        r = raw[i]
        g = raw[i + 1]
        b = raw[i + 2]
        a = raw[i + 3]
        if r == prev_r and g == prev_g and b == prev_b and a == prev_a:
            run += 1
            if run == 62 or i + 4 == n_px * 4:
                append(0xC0 | (run - 1))
                run = 0
            continue
        if run > 0:
            append(0xC0 | (run - 1))
            run = 0
        key = (r << 24) | (g << 16) | (b << 8) | a
        h_idx = (r * 3 + g * 5 + b * 7 + a * 11) & 63
        if index[h_idx] == key:
            append(h_idx)
        else:
            index[h_idx] = key
            if a == prev_a:
                vr = (r - prev_r) & 0xFF
                if vr >= 128:
                    vr -= 256
                vg = (g - prev_g) & 0xFF
                if vg >= 128:
                    vg -= 256
                vb = (b - prev_b) & 0xFF
                if vb >= 128:
                    vb -= 256
                if -2 <= vr <= 1 and -2 <= vg <= 1 and -2 <= vb <= 1:
                    append(0x40 | ((vr + 2) << 4) | ((vg + 2) << 2) | (vb + 2))
                else:
                    vgr = vr - vg
                    vgb = vb - vg
                    if -32 <= vg <= 31 and -8 <= vgr <= 7 and -8 <= vgb <= 7:
                        append(0x80 | (vg + 32))
                        append(((vgr + 8) << 4) | (vgb + 8))
                    else:
                        extend((0xFE, r, g, b))
            else:
                extend((0xFF, r, g, b, a))
        prev_r, prev_g, prev_b, prev_a = r, g, b, a

    out += QOI_END
    return bytes(out)


def _glb_read_accessor(gltf: dict, bin_chunk: bytes, acc_idx: int) -> np.ndarray:
    """Read a glTF 2.0 binary accessor directly into a NumPy array (exact, zero loss)."""
    acc = gltf["accessors"][acc_idx]
    bv = gltf["bufferViews"][acc["bufferView"]]
    comp_map = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
    type_counts = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}
    dtype = comp_map[acc["componentType"]]
    ncomp = type_counts[acc["type"]]
    count = acc["count"]
    byte_off = bv.get("byteOffset", 0) + acc.get("byteOffset", 0)
    stride = bv.get("byteStride")
    elem_bytes = np.dtype(dtype).itemsize * ncomp
    if stride and stride != elem_bytes:
        arr = np.empty((count, ncomp), dtype=dtype)
        for i in range(count):
            off = byte_off + i * stride
            arr[i] = np.frombuffer(bin_chunk, dtype=dtype, count=ncomp, offset=off)
        return arr if ncomp > 1 else arr.reshape((count,))
    raw = np.frombuffer(bin_chunk, dtype=dtype, count=count * ncomp, offset=byte_off)
    return raw.reshape((count, ncomp)).copy() if ncomp > 1 else raw.copy()


def _node_local_matrix(node: dict) -> np.ndarray:
    if "matrix" in node:
        return np.asarray(node["matrix"], dtype=np.float64).reshape((4, 4)).T
    t = np.asarray(node.get("translation", [0.0, 0.0, 0.0]), dtype=np.float64)
    q = np.asarray(node.get("rotation", [0.0, 0.0, 0.0, 1.0]), dtype=np.float64)
    s = np.asarray(node.get("scale", [1.0, 1.0, 1.0]), dtype=np.float64)
    x, y, z, w = q
    rot = np.array(
        [
            [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
            [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
            [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)],
        ],
        dtype=np.float64,
    )
    m = np.eye(4, dtype=np.float64)
    m[:3, :3] = rot * s[None, :]
    m[:3, 3] = t
    return m


def _orthonormalize_tangents_batch(nrm: np.ndarray, tan_xyz: np.ndarray, tan_w: np.ndarray) -> np.ndarray:
    """Gram-Schmidt orthonormalize tangents against unit normals, guaranteeing |N·T| < 1e-6."""
    n_len = np.linalg.norm(nrm, axis=1, keepdims=True)
    n_unit = np.where(n_len > 1e-8, nrm / np.maximum(n_len, 1e-8), np.array([[0.0, 1.0, 0.0]]))
    dot_nt = np.sum(n_unit * tan_xyz, axis=1, keepdims=True)
    t_ortho = tan_xyz - n_unit * dot_nt
    t_len = np.linalg.norm(t_ortho, axis=1, keepdims=True)

    fallback_axis = np.where(
        np.abs(n_unit[:, 1:2]) > 0.9,
        np.array([[1.0, 0.0, 0.0]]),
        np.array([[0.0, 1.0, 0.0]]),
    )
    fb_t = np.cross(fallback_axis, n_unit)
    fb_len = np.linalg.norm(fb_t, axis=1, keepdims=True)
    fb_t = fb_t / np.maximum(fb_len, 1e-8)

    t_unit = np.where(t_len > 1e-6, t_ortho / np.maximum(t_len, 1e-6), fb_t)
    w_unit = np.where(tan_w >= 0.0, 1.0, -1.0)
    return np.column_stack([t_unit, w_unit])


def compute_tangents(pos: np.ndarray, nrm: np.ndarray, uv: np.ndarray, faces: np.ndarray) -> np.ndarray:
    """Compute smooth MikkTSpace-compatible per-vertex tangents (xyz + w handedness) as fallback."""
    n_verts = len(pos)
    tan1 = np.zeros((n_verts, 3), dtype=np.float64)
    tan2 = np.zeros((n_verts, 3), dtype=np.float64)

    p0 = pos[faces[:, 0]]
    p1 = pos[faces[:, 1]]
    p2 = pos[faces[:, 2]]
    u0 = uv[faces[:, 0]]
    u1 = uv[faces[:, 1]]
    u2 = uv[faces[:, 2]]

    e1 = p1 - p0
    e2 = p2 - p0
    du1 = u1[:, 0] - u0[:, 0]
    dv1 = u1[:, 1] - u0[:, 1]
    du2 = u2[:, 0] - u0[:, 0]
    dv2 = u2[:, 1] - u0[:, 1]

    det = du1 * dv2 - du2 * dv1
    inv_det = np.where(np.abs(det) > 1e-8, 1.0 / np.where(np.abs(det) > 1e-8, det, 1.0), 0.0)
    sdir = (e1 * dv2[:, None] - e2 * dv1[:, None]) * inv_det[:, None]
    tdir = (e2 * du1[:, None] - e1 * du2[:, None]) * inv_det[:, None]

    for k in range(3):
        np.add.at(tan1, faces[:, k], sdir)
        np.add.at(tan2, faces[:, k], tdir)

    n_len = np.linalg.norm(nrm, axis=1, keepdims=True)
    n_unit = np.where(n_len > 1e-8, nrm / np.maximum(n_len, 1e-8), np.array([[0.0, 1.0, 0.0]]))
    dot_nt = np.sum(n_unit * tan1, axis=1, keepdims=True)
    t = tan1 - n_unit * dot_nt
    t_len = np.linalg.norm(t, axis=1, keepdims=True)
    fallback = np.where(np.abs(n_unit[:, 1:2]) > 0.9, np.array([[1.0, 0.0, 0.0]]), np.array([[0.0, 1.0, 0.0]]))
    fb_t = np.cross(fallback, n_unit)
    fb_len = np.linalg.norm(fb_t, axis=1, keepdims=True)
    fb_t = fb_t / np.maximum(fb_len, 1e-8)
    t_unit = np.where(t_len > 1e-6, t / np.maximum(t_len, 1e-6), fb_t)

    w = np.where(np.sum(np.cross(n_unit, t_unit) * tan2, axis=1) > 0.0, -1.0, 1.0)
    return np.column_stack([t_unit, w]).astype(np.float32)


def load_glb_merged(
    glb_path: Path,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray, tuple[float, float, float] | None]:
    """Read GLB directly from glTF 2.0 JSON+BIN chunks.

    Preserves exact Blender normals, TEXCOORD_0 UVs, authored MikkTSpace TANGENTs (with fallback),
    per-primitive `team` material flags (`TEAM_TINT_FLAG`), turret layer tags, and detects the
    authored `turret_body` pivot in GLB world metres.
    """
    blob = glb_path.read_bytes()
    magic, _version, _total_len = struct.unpack_from("<4sII", blob, 0)
    if magic != b"glTF":
        raise ValueError(f"{glb_path} is not a binary GLB file")
    pos_b = 12
    gltf_json = None
    bin_chunk = b""
    while pos_b < len(blob):
        clen, ctype = struct.unpack_from("<II", blob, pos_b)
        cdata = blob[pos_b + 8 : pos_b + 8 + clen]
        if ctype == 0x4E4F534A:
            gltf_json = json.loads(cdata.decode("utf-8"))
        elif ctype == 0x004E4942:
            bin_chunk = cdata
        pos_b += 8 + clen
    if gltf_json is None:
        raise ValueError(f"{glb_path} missing JSON chunk")

    nodes = gltf_json.get("nodes", [])
    meshes = gltf_json.get("meshes", [])
    materials = gltf_json.get("materials", [])
    scenes = gltf_json.get("scenes", [])
    root_ids = scenes[gltf_json.get("scene", 0)].get("nodes", []) if scenes else list(range(len(nodes)))

    pos_list, nrm_list, uv_list, tan_list = [], [], [], []
    face_list, layer_list, flag_list = [], [], []
    vert_offset = 0
    detected_turret_pivot: tuple[float, float, float] | None = None

    def walk(nid: int, parent_mat: np.ndarray) -> None:
        nonlocal vert_offset, detected_turret_pivot
        node = nodes[nid]
        world = parent_mat @ _node_local_matrix(node)
        node_name = node.get("name", "")
        if "mesh" in node:
            mesh = meshes[node["mesh"]]
            low_name = f"{node_name}_{mesh.get('name', '')}".lower()
            is_turret = not low_name.startswith("hull_") and any(tok in low_name for tok in TURRET_TOKENS)
            if is_turret and (
                detected_turret_pivot is None or "turret_body" in node_name.lower()
            ):
                tw = world[:3, 3]
                if "turret_body" in node_name.lower() or float(np.linalg.norm(tw)) > 1e-6:
                    detected_turret_pivot = (float(tw[0]), float(tw[1]), float(tw[2]))

            rot = world[:3, :3]
            trans = world[:3, 3]
            det_rot = float(np.linalg.det(rot))
            try:
                n_mat = np.linalg.inv(rot).T
            except np.linalg.LinAlgError:
                n_mat = rot

            for prim in mesh.get("primitives", []):
                attrs = prim["attributes"]
                v = _glb_read_accessor(gltf_json, bin_chunk, attrs["POSITION"]).astype(np.float64)
                if "indices" in prim:
                    idx = _glb_read_accessor(gltf_json, bin_chunk, prim["indices"]).astype(np.int64)
                    f = idx.reshape((-1, 3))
                else:
                    f = np.arange(len(v), dtype=np.int64).reshape((-1, 3))

                if "NORMAL" in attrs:
                    n = _glb_read_accessor(gltf_json, bin_chunk, attrs["NORMAL"]).astype(np.float64)
                else:
                    n = np.zeros_like(v)
                    e1 = v[f[:, 1]] - v[f[:, 0]]
                    e2 = v[f[:, 2]] - v[f[:, 0]]
                    fn = np.cross(e1, e2)
                    for k in range(3):
                        np.add.at(n, f[:, k], fn)

                if "TEXCOORD_0" in attrs:
                    uv = _glb_read_accessor(gltf_json, bin_chunk, attrs["TEXCOORD_0"]).astype(np.float64)
                else:
                    raise ValueError(f"GLB mesh '{low_name}' primitive missing TEXCOORD_0 attribute")

                v_world = v @ rot.T + trans
                n_world = n @ n_mat.T
                n_len = np.linalg.norm(n_world, axis=1, keepdims=True)
                n_world = np.where(n_len > 1e-8, n_world / np.maximum(n_len, 1e-8), np.array([0.0, 1.0, 0.0]))

                if "TANGENT" in attrs:
                    raw_t = _glb_read_accessor(gltf_json, bin_chunk, attrs["TANGENT"]).astype(np.float64)
                    t_xyz = raw_t[:, :3] @ rot.T
                    t_w = raw_t[:, 3] * (-1.0 if det_rot < 0.0 else 1.0)
                    t_world = _orthonormalize_tangents_batch(n_world, t_xyz, t_w)
                else:
                    t_world = compute_tangents(v_world, n_world, uv, f).astype(np.float64)

                material = {}
                if "material" in prim and 0 <= prim["material"] < len(materials):
                    material = materials[prim["material"]]

                pos_list.append(v_world)
                nrm_list.append(n_world)
                uv_list.append(uv)
                tan_list.append(t_world)
                face_list.append((f[:, ::-1] if det_rot < 0 else f) + vert_offset)
                layer_list.append(np.full(len(f), 1 if is_turret else 0, dtype=np.uint8))
                flag_list.append(np.full(len(f), surface_flags(node, mesh, material), dtype=np.uint8))
                vert_offset += len(v_world)

        for child in node.get("children", []):
            walk(child, world)

    for rid in root_ids:
        walk(rid, np.eye(4, dtype=np.float64))

    if not pos_list:
        raise ValueError(f"No mesh geometry found in {glb_path}")

    return (
        np.vstack(pos_list),
        np.vstack(nrm_list),
        np.vstack(uv_list),
        np.vstack(tan_list),
        np.vstack(face_list),
        np.concatenate(layer_list),
        np.concatenate(flag_list),
        detected_turret_pivot,
    )


def _orthonormalize_vertex_inplace(mid: np.ndarray) -> None:
    """In-place Gram-Schmidt orthonormalization of normal [3:6] and tangent [8:12] on a 12-float vertex."""
    nx, ny, nz = float(mid[3]), float(mid[4]), float(mid[5])
    n_len = math.sqrt(nx * nx + ny * ny + nz * nz)
    if n_len > 1e-7:
        nx /= n_len
        ny /= n_len
        nz /= n_len
    else:
        nx, ny, nz = 0.0, 1.0, 0.0
    mid[3], mid[4], mid[5] = nx, ny, nz

    tx, ty, tz = float(mid[8]), float(mid[9]), float(mid[10])
    dot_nt = nx * tx + ny * ty + nz * tz
    tx -= nx * dot_nt
    ty -= ny * dot_nt
    tz -= nz * dot_nt
    t_len = math.sqrt(tx * tx + ty * ty + tz * tz)
    if t_len > 1e-6:
        tx /= t_len
        ty /= t_len
        tz /= t_len
    else:
        # Construct deterministic orthonormal fallback perpendicular to N
        if abs(ny) > 0.9:
            ax, ay, az = 1.0, 0.0, 0.0
        else:
            ax, ay, az = 0.0, 1.0, 0.0
        tx = ay * nz - az * ny
        ty = az * nx - ax * nz
        tz = ax * ny - ay * nx
        fl = math.sqrt(tx * tx + ty * ty + tz * tz)
        if fl > 1e-8:
            tx /= fl
            ty /= fl
            tz /= fl
        else:
            tx, ty, tz = 1.0, 0.0, 0.0
    mid[8], mid[9], mid[10] = tx, ty, tz
    mid[11] = 1.0 if float(mid[11]) >= 0.0 else -1.0


def clip_polygon_plane(verts: list[np.ndarray], axis: int, plane_val: float, keep_ge: bool) -> list[np.ndarray]:
    """Clip a polygon of 12-float vertices (pos3, nrm3, uv2, tan4) against x[axis] >= or <= plane_val."""
    if not verts:
        return []
    out: list[np.ndarray] = []
    n = len(verts)
    for i in range(n):
        a = verts[i]
        b = verts[(i + 1) % n]
        da = (a[axis] - plane_val) if keep_ge else (plane_val - a[axis])
        db = (b[axis] - plane_val) if keep_ge else (plane_val - b[axis])
        in_a = da >= -1e-7
        in_b = db >= -1e-7
        if in_a:
            out.append(a)
        if in_a != in_b:
            denom = da - db
            t = 0.0 if abs(denom) < 1e-12 else max(0.0, min(1.0, da / denom))
            mid = a + (b - a) * t
            # Pin intersection strictly onto the cutting plane to eliminate floating-point drift
            mid[axis] = plane_val
            _orthonormalize_vertex_inplace(mid)
            mid[11] = 1.0 if a[11] >= 0.0 else -1.0
            if len(mid) == 24:
                mid[12+axis] = plane_val
                _orthonormalize_vertex_inplace(mid[12:])
                mid[23] = a[23]
            out.append(mid)
    return out


def _sample_triangles_dense(pos_cells: np.ndarray, faces: np.ndarray, dims: tuple[int, int, int]) -> np.ndarray:
    """Watertight surface voxelization for arbitrary triangle sizes (adaptive barycentric subdivisions)."""
    nx, ny, nz = dims
    grid = np.zeros((nx, ny, nz), dtype=bool)
    v0 = pos_cells[faces[:, 0]]
    v1 = pos_cells[faces[:, 1]]
    v2 = pos_cells[faces[:, 2]]

    edge_len = np.maximum(
        np.linalg.norm(v1 - v0, axis=1),
        np.maximum(np.linalg.norm(v2 - v1, axis=1), np.linalg.norm(v0 - v2, axis=1)),
    )

    def _mark(pts: np.ndarray) -> None:
        if len(pts) == 0:
            return
        ix = np.clip(np.floor(pts[:, 0]).astype(np.int32), 0, nx - 1)
        iy = np.clip(np.floor(pts[:, 1]).astype(np.int32), 0, ny - 1)
        iz = np.clip(np.floor(pts[:, 2]).astype(np.int32), 0, nz - 1)
        grid[ix, iy, iz] = True

    _mark(v0)
    _mark(v1)
    _mark(v2)
    _mark((v0 + v1 + v2) / 3.0)
    _mark(0.5 * (v0 + v1))
    _mark(0.5 * (v1 + v2))
    _mark(0.5 * (v2 + v0))

    for lo_e, hi_e, subdiv in ((0.55, 2.2, 4), (2.2, 6.5, 12), (6.5, 1e9, 32)):
        idx = np.where((edge_len > lo_e) & (edge_len <= hi_e))[0]
        if len(idx) == 0:
            continue
        p0, p1, p2 = v0[idx], v1[idx], v2[idx]
        step = 1.0 / subdiv
        chunks = []
        for iu in range(subdiv + 1):
            u_s = iu * step
            for iv in range(subdiv + 1 - iu):
                v_s = iv * step
                w_s = max(0.0, 1.0 - u_s - v_s)
                chunks.append(p0 * w_s + p1 * u_s + p2 * v_s)
        _mark(np.vstack(chunks))

    return grid


def voxelize_and_assign(
    pos_cells: np.ndarray,
    nrm: np.ndarray,
    uv: np.ndarray,
    tan: np.ndarray,
    faces: np.ndarray,
    face_layers: np.ndarray,
    face_flags: np.ndarray,
    dims: tuple[int, int, int],
    turret_y: int,
    slice_to_cells: bool = True,
    weld_reference=None,
    fixed_grid=None,
):
    """Build solid voxel occupancy grid + 100% voxel-sliced triangles with exact owner bounds."""
    nx, ny, nz = dims

    # Ensure input tangents are strictly Gram-Schmidt orthonormal before slicing
    tan_ortho = _orthonormalize_tangents_batch(nrm, tan[:, :3], tan[:, 3])
    vert_attr = np.hstack([pos_cells, nrm, uv, tan_ortho]).astype(np.float64)
    if weld_reference is not None:
        ref_n, ref_uv, ref_t, ref_f = weld_reference
        ref_t = _orthonormalize_tangents_batch(ref_n, ref_t[:,:3], ref_t[:,3])
        ref_attrs = np.hstack([ref_n,ref_uv,ref_t])[ref_f]
    # Each entry: (poly_arr, owner_cell_xyz, layer, flags)
    sliced_polys: list[tuple[np.ndarray, tuple[int, int, int], int, int]] = []

    def _poly_owner_and_layer(poly_arr: np.ndarray, authored_layer: int) -> tuple[tuple[int, int, int], int]:
        pmin = poly_arr[:, :3].min(axis=0)
        pmax = poly_arr[:, :3].max(axis=0)
        mid = 0.5 * (pmin + pmax)
        ix = max(0, min(nx - 1, int(math.floor(float(mid[0])))))
        iz = max(0, min(nz - 1, int(math.floor(float(mid[2])))))

        # If a horizontal polygon lies directly ON the turret split plane y == turret_y,
        # keep it on its authored side (both cells [turret_y-1, turret_y] and [turret_y, turret_y+1]
        # contain y == turret_y on their boundary, so outside_owner remains 0!).
        if turret_y > 0 and abs(float(pmin[1]) - turret_y) <= 1e-5 and abs(float(pmax[1]) - turret_y) <= 1e-5:
            iy = turret_y if authored_layer == 1 else (turret_y - 1)
        else:
            iy = max(0, min(ny - 1, int(math.floor(float(mid[1])))))
            # Snap exact-boundary slivers along X/Y/Z into the cell that fully contains [pmin, pmax]
            if float(pmax[0]) <= float(ix) + 1e-5 and ix > 0 and float(pmin[0]) < float(ix) - 1e-5:
                ix -= 1
            if float(pmax[1]) <= float(iy) + 1e-5 and iy > 0 and float(pmin[1]) < float(iy) - 1e-5:
                iy -= 1
            if float(pmax[2]) <= float(iz) + 1e-5 and iz > 0 and float(pmin[2]) < float(iz) - 1e-5:
                iz -= 1

        lay = 1 if (turret_y > 0 and iy >= turret_y) else 0
        return (ix, iy, iz), lay

    for fi in range(len(faces)):
        i0, i1, i2 = int(faces[fi, 0]), int(faces[fi, 1]), int(faces[fi, 2])
        tri_v = [vert_attr[i0].copy(), vert_attr[i1].copy(), vert_attr[i2].copy()]
        # w is discrete. A shared vertex on a mirrored UV seam must not
        # interpolate through zero when the triangle is clipped to owners.
        if not (tri_v[0][11] == tri_v[1][11] == tri_v[2][11]):
            a, b, c = tri_v
            u, v = b[6:8] - a[6:8], c[6:8] - a[6:8]
            det = u[0]*v[1] - u[1]*v[0]
            orient = np.dot(np.cross(b[:3]-a[:3], c[:3]-a[:3]), a[3:6]+b[3:6]+c[3:6])
            # Bevy's tangent convention has the opposite sign to glTF.
            sign = -np.sign(det * orient) if det * orient else np.sign(a[11]+b[11]+c[11])
            for vertex in tri_v:
                vertex[11] = sign
        if weld_reference is not None:
            # Clip both attribute sets with the very same intersections. Only
            # the previous weld key chooses XYZ. UV and TBN remain independent.
            ref = np.column_stack((pos_cells[faces[fi]],ref_attrs[fi]))
            if np.ptp(ref[:,11]):
                a,b,c = ref
                du,dv = b[6:8]-a[6:8],c[6:8]-a[6:8]
                orient = np.dot(np.cross(b[:3]-a[:3],c[:3]-a[:3]),ref[:,3:6].sum(0))
                det = du[0]*dv[1]-du[1]*dv[0]
                ref[:,11] = -np.sign(det*orient) if det*orient else np.sign(ref[:,11].sum())
            tri_v = list(np.hstack((tri_v,ref)))
        authored_layer = int(face_layers[fi]) if turret_y > 0 else 0
        tflag = int(face_flags[fi])

        xs = (tri_v[0][0], tri_v[1][0], tri_v[2][0])
        ys = (tri_v[0][1], tri_v[1][1], tri_v[2][1])
        zs = (tri_v[0][2], tri_v[1][2], tri_v[2][2])
        x0, x1 = max(0, int(math.floor(min(xs)))), min(nx - 1, int(math.floor(max(xs))))
        y0, y1 = max(0, int(math.floor(min(ys)))), min(ny - 1, int(math.floor(max(ys))))
        z0, z1 = max(0, int(math.floor(min(zs)))), min(nz - 1, int(math.floor(max(zs))))

        spans_cells = (x1 > x0) or (y1 > y0) or (z1 > z0)
        if not slice_to_cells or not spans_cells:
            poly_arr = np.asarray(tri_v, dtype=np.float64)
            cell_xyz, lay = _poly_owner_and_layer(poly_arr, authored_layer)
            sliced_polys.append((poly_arr, cell_xyz, lay, tflag))
            continue

        polys = [tri_v]
        for axis, lo_i, hi_i in ((0, x0, x1), (1, y0, y1), (2, z0, z1)):
            for cut in range(lo_i + 1, hi_i + 1):
                next_polys = []
                cval = float(cut)
                for poly in polys:
                    c_min = min(v[axis] for v in poly)
                    c_max = max(v[axis] for v in poly)
                    if c_max <= cval + 1e-6:
                        next_polys.append(poly)
                    elif c_min >= cval - 1e-6:
                        next_polys.append(poly)
                    else:
                        p_lo = clip_polygon_plane(poly, axis, cval, False)
                        p_hi = clip_polygon_plane(poly, axis, cval, True)
                        if len(p_lo) >= 3:
                            next_polys.append(p_lo)
                        if len(p_hi) >= 3:
                            next_polys.append(p_hi)
                polys = next_polys
                if not polys:
                    break

        for poly in polys:
            poly_arr = np.asarray(poly, dtype=np.float64)
            # Filter out zero-area degenerate slivers from boundary clipping
            e1 = poly_arr[1, :3] - poly_arr[0, :3]
            area2 = 0.0
            for k in range(2, len(poly_arr)):
                e2 = poly_arr[k, :3] - poly_arr[0, :3]
                cr = np.cross(e1, e2)
                area2 += float(cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2])
                e1 = e2
            if area2 < 1e-12:
                continue
            cell_xyz, lay = _poly_owner_and_layer(poly_arr, authored_layer)
            sliced_polys.append((poly_arr, cell_xyz, lay, tflag))

    # 2. Build 3D solid voxel grid: dense surface + 3D interior cavity fill
    if fixed_grid is None:
        from scipy import ndimage
        from scipy.spatial import cKDTree

        grid = _sample_triangles_dense(pos_cells, faces, dims)
        grid |= ndimage.binary_fill_holes(grid)

        # Mark EVERY exact cell owning a sliced polygon so 100% of sliced polygons map to their own cell!
        for _poly_arr, (ix, iy, iz), _lay, _tflag in sliced_polys:
            grid[ix, iy, iz] = True

        # Ensure single 6-connected component overall AND per bearing half when turret_y > 0
        # (only ADDS bridge voxels, NEVER deletes occupied surface voxels!)
        struct6 = ndimage.generate_binary_structure(3, 1)

        def _connect_6_keep_all(sub: np.ndarray) -> np.ndarray:
            for _ in range(8):
                labeled, n_comp = ndimage.label(sub, structure=struct6)
                if n_comp <= 1:
                    return sub
                sizes = ndimage.sum(sub, labeled, range(1, n_comp + 1))
                main_label = int(np.argmax(sizes)) + 1
                pts_m = np.argwhere(labeled == main_label)
                tree_m = cKDTree(pts_m)
                for cid in range(1, n_comp + 1):
                    if cid == main_label:
                        continue
                    pts_c = np.argwhere(labeled == cid)
                    dists, idxs = tree_m.query(pts_c)
                    best_i = int(np.argmin(dists))
                    ax, ay, az = [int(v) for v in pts_c[best_i]]
                    bx, by, bz = [int(v) for v in pts_m[int(idxs[best_i])]]
                    cx, cy, cz = ax, ay, az
                    while cx != bx:
                        cx += 1 if bx > cx else -1
                        sub[cx, cy, cz] = True
                    while cy != by:
                        cy += 1 if by > cy else -1
                        sub[cx, cy, cz] = True
                    while cz != bz:
                        cz += 1 if bz > cz else -1
                        sub[cx, cy, cz] = True
            return sub

        if turret_y > 0:
            if not np.any(grid[:, :turret_y, :]):
                grid[nx // 2, max(0, turret_y - 1), nz // 2] = True
            if not np.any(grid[:, turret_y:, :]):
                grid[nx // 2, turret_y, nz // 2] = True
            grid[:, :turret_y, :] = _connect_6_keep_all(grid[:, :turret_y, :].copy())
            grid[:, turret_y:, :] = _connect_6_keep_all(grid[:, turret_y:, :].copy())
            if not np.any(grid[:, turret_y - 1, :] & grid[:, turret_y, :]):
                pts_hi = np.argwhere(grid[:, turret_y:, :])
                tx = int(round(float(pts_hi[:, 0].mean())))
                tz = int(round(float(pts_hi[:, 2].mean())))
                grid[tx, turret_y - 1, tz] = True
                grid[tx, turret_y, tz] = True
                grid[:, :turret_y, :] = _connect_6_keep_all(grid[:, :turret_y, :].copy())
                grid[:, turret_y:, :] = _connect_6_keep_all(grid[:, turret_y:, :].copy())
        else:
            grid = _connect_6_keep_all(grid)

    else:
        if fixed_grid.shape != dims or fixed_grid.dtype != np.bool_:
            raise ValueError("Incompatible authoritative grid")
        grid = fixed_grid
    occ = np.argwhere(grid)
    order = np.lexsort((occ[:, 0], occ[:, 1], occ[:, 2]))
    occ = occ[order]
    cell_to_id = {(int(x), int(y), int(z)): cid for cid, (x, y, z) in enumerate(occ)}

    # 3. Emit welded indexed triangles + post-weld Gram-Schmidt & degenerate area filter!
    vert_map: dict[bytes, int] = {}
    out_verts: list[np.ndarray] = []
    out_tris: list[tuple[int, int, int, int, int, int]] = []
    q_scales = np.array(
        [4096.0, 4096.0, 4096.0, 1024.0, 1024.0, 1024.0, 16384.0, 16384.0, 1024.0, 1024.0, 1024.0, 2.0],
        dtype=np.float32,
    )

    locked_positions = {}

    def _intern_vert(v: np.ndarray) -> int:
        v_clean = v[:12].copy()
        _orthonormalize_vertex_inplace(v_clean)
        v32 = v_clean.astype(np.float32)
        q = np.round(v32 * q_scales).astype(np.int32).tobytes()
        if fixed_grid is not None:
            # Never weld a boundary onto a point just beyond its owner plane.
            q += (v32[:3] == np.rint(v32[:3])).tobytes()
            # Near-coincident points on opposite sides of a cell wall have
            # the same quantized position but cannot share an owner.
            q += np.floor(v32[:3]).astype("u1").tobytes()
        if weld_reference is not None:
            old = v[12:].copy()
            _orthonormalize_vertex_inplace(old)
            key = np.round(old.astype(np.float32)*q_scales).astype(np.int32).tobytes()
            v32[:3] = locked_positions.setdefault(key,v32[:3].copy())
            q += v32[:3].tobytes()
        idx = vert_map.get(q)
        if idx is None:
            idx = len(out_verts)
            vert_map[q] = idx
            out_verts.append(v32)
        return idx

    for poly_arr, cell_xyz, lay, tflag in sliced_polys:
        if fixed_grid is not None and cell_xyz not in cell_to_id:
            # Intersect the detail mesh with the authoritative union of cells.
            continue
        owner = cell_to_id[cell_xyz]
        if fixed_grid is not None:
            poly_arr[:, :3] = np.clip(poly_arr[:, :3], cell_xyz, np.add(cell_xyz, 1))
        v_ids = [_intern_vert(v) for v in poly_arr]
        for k in range(2, len(v_ids)):
            a, b, d_v = v_ids[0], v_ids[k - 1], v_ids[k]
            if a == b or b == d_v or a == d_v:
                continue
            pa = out_verts[a][:3]
            pb = out_verts[b][:3]
            pd = out_verts[d_v][:3]
            e1 = pb - pa
            e2 = pd - pa
            cx_a = float(e1[1] * e2[2] - e1[2] * e2[1])
            cy_a = float(e1[2] * e2[0] - e1[0] * e2[2])
            cz_a = float(e1[0] * e2[1] - e1[1] * e2[0])
            area = 0.5 * math.sqrt(cx_a * cx_a + cy_a * cy_a + cz_a * cz_a)
            if area < 1e-8:
                continue
            out_tris.append((a, b, d_v, owner, lay, tflag))

    vertices, triangles = compact_vertices(np.asarray(out_verts, dtype=np.float32), out_tris)
    return occ, grid, vertices, triangles


def compact_vertices(vertices, triangles):
    """Stable gather after the last area rejection. No requantization or welding."""
    used = np.zeros(len(vertices), dtype=bool)
    for a, b, c, *_ in triangles:
        used[a] = used[b] = used[c] = True
    if used.all():
        return vertices, triangles
    remap = (used.cumsum() - 1).tolist()
    return vertices[used], [(remap[a], remap[b], remap[c], *tail) for a, b, c, *tail in triangles]


def assign_roles_and_finishes(
    occ: np.ndarray,
    dims: tuple[int, int, int],
    turret_y: int,
    pivot_x_cell: float | None = None,
) -> tuple[
    list[tuple[int, int, int, int]],
    tuple[int, int, int, int],
    tuple[int, int, int],
    list[tuple[list[int], list[int], int]],
    dict[str, int],
]:
    """Assign realistic deterministic gameplay roles (`CORE`, compact `ENGINE`, barrel `WEAPON`, `SENSOR`, `ARMOUR`)
    with canonical finish codes from `crates/voxel/src/unit.rs` and exact fuel sync with `mesh_to_studio.py`.
    """
    from scipy import ndimage

    nx, ny, nz = dims
    occ_set = {(int(x), int(y), int(z)) for x, y, z in occ}
    hull_max_y = turret_y if turret_y > 0 else ny
    zc = nz // 2
    piv_x = pivot_x_cell if pivot_x_cell is not None else nx * 0.5

    # 1. Deeply buried CORE block below turret_y (3x3x3 or 2x2x2 or 1x1x1) near turret pivot
    core_cells: set[tuple[int, int, int]] = set()
    best_side = 1
    best_origin = (int(round(piv_x)), max(1, hull_max_y // 2), zc)
    for side in (3, 2, 1):
        found = None
        best_dist = 1e9
        for x in range(1, max(2, nx - side)):
            for y in range(1, max(2, hull_max_y - side)):
                for z in range(1, max(2, nz - side)):
                    ok = True
                    for dx in range(-1, side + 1):
                        for dy in range(-1, side + 1):
                            for dz in range(-1, side + 1):
                                if (x + dx, y + dy, z + dz) not in occ_set:
                                    in_x = 0 <= dx < side
                                    in_y = 0 <= dy < side
                                    in_z = 0 <= dz < side
                                    if int(in_x) + int(in_y) + int(in_z) >= 2:
                                        ok = False
                                        break
                            if not ok:
                                break
                        if not ok:
                            break
                    if ok:
                        d = (
                            (x + side * 0.5 - piv_x) ** 2
                            + (y + side * 0.5 - hull_max_y * 0.50) ** 2
                            + (z + side * 0.5 - nz * 0.5) ** 2
                        )
                        if d < best_dist:
                            best_dist = d
                            found = (x, y, z)
        if found is not None:
            best_side = side
            best_origin = found
            for dx in range(side):
                for dy in range(side):
                    for dz in range(side):
                        core_cells.add((found[0] + dx, found[1] + dy, found[2] + dz))
            break

    if not core_cells:
        hull_pts = [p for p in occ if p[1] < hull_max_y]
        if not hull_pts:
            raise ValueError("No solid hull cells below the turret bearing")
        mid = hull_pts[len(hull_pts) // 2]
        best_origin = (int(mid[0]), int(mid[1]), int(mid[2]))
        best_side = 1
        core_cells.add(best_origin)

    # 2. Compact, 1-connected rear armored ENGINE bay behind CORE (~80..160 cells, NOT 2700!)
    hull_min_x = min(int(p[0]) for p in occ if int(p[1]) < hull_max_y)
    eng_x_hi = best_origin[0] - 1
    eng_x_lo = max(hull_min_x + 2, eng_x_hi - 7)
    eng_y_lo = max(1, min(hull_max_y - 2, best_origin[1]))
    eng_y_hi = min(hull_max_y - 2, eng_y_lo + 3)
    eng_z_lo = max(1, zc - 3)
    eng_z_hi = min(nz - 2, zc + 3)

    eng_grid = np.zeros(dims, dtype=bool)
    for x, y, z in occ:
        ix, iy, iz = int(x), int(y), int(z)
        if (ix, iy, iz) in core_cells or iy >= hull_max_y:
            continue
        if eng_x_lo <= ix <= eng_x_hi and eng_y_lo <= iy <= eng_y_hi and eng_z_lo <= iz <= eng_z_hi:
            eng_grid[ix, iy, iz] = True

    engine_cells: set[tuple[int, int, int]] = set()
    if np.any(eng_grid):
        struct6 = ndimage.generate_binary_structure(3, 1)
        labeled, n_comp = ndimage.label(eng_grid, structure=struct6)
        sizes = ndimage.sum(eng_grid, labeled, range(1, n_comp + 1))
        main_cid = int(np.argmax(sizes)) + 1
        for x, y, z in np.argwhere(labeled == main_cid):
            engine_cells.add((int(x), int(y), int(z)))

    if not engine_cells:
        # Fallback for compact/small test meshes: up to 8 connected hull cells behind core
        hull_non_core = [
            (int(x), int(y), int(z))
            for x, y, z in occ
            if (int(x), int(y), int(z)) not in core_cells and int(y) < hull_max_y
        ]
        hull_non_core.sort(key=lambda p: (abs(p[0] - (best_origin[0] - 1)), abs(p[2] - zc), abs(p[1] - best_origin[1])))
        if hull_non_core:
            seed = hull_non_core[0]
            engine_cells.add(seed)
            frontier = [seed]
            hull_set = set(hull_non_core)
            while frontier and len(engine_cells) < 8:
                cx0, cy0, cz0 = frontier.pop(0)
                for dx, dy, dz in ((-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1), (0, -1, 0), (0, 1, 0)):
                    nb = (cx0 + dx, cy0 + dy, cz0 + dz)
                    if nb in hull_set and nb not in engine_cells:
                        engine_cells.add(nb)
                        frontier.append(nb)
                        if len(engine_cells) >= 8:
                            break

    # Exact fuel cell formula matching `mesh_to_studio.body_definition` (closest engine cell to mean!)
    if engine_cells:
        eng_list = sorted(engine_cells, key=lambda p: (p[2], p[1], p[0]))
        mx = sum(p[0] for p in eng_list) / len(eng_list)
        my = sum(p[1] for p in eng_list) / len(eng_list)
        mz = sum(p[2] for p in eng_list) / len(eng_list)
        fuel_cell = min(eng_list, key=lambda p: (p[0] - mx) ** 2 + (p[1] - my) ** 2 + (p[2] - mz) ** 2)
    else:
        raise ValueError("Hull needs a non-core engine cell for Studio fuel")

    # 3. WEAPON barrel cells: continuous horizontal +X bore strictly from breech/mantlet to muzzle
    weapon_cells: set[tuple[int, int, int]] = set()
    barrels: list[tuple[list[int], list[int], int]] = []
    if turret_y > 0:
        turret_pts = [p for p in occ if int(p[1]) >= turret_y]
        if turret_pts:
            breech_min_x = int(math.floor(piv_x))
            best_run: list[tuple[int, int, int]] = []
            for y in range(turret_y, ny):
                for z in range(max(0, zc - 2), min(nz, zc + 3)):
                    xs = sorted(int(p[0]) for p in turret_pts if int(p[1]) == y and int(p[2]) == z)
                    if not xs:
                        continue
                    # Trace continuous run backwards from muzzle (xs[-1]) stopping at turret breech!
                    run = [xs[-1]]
                    for xv in reversed(xs[:-1]):
                        if xv == run[-1] - 1 and xv >= breech_min_x:
                            run.append(xv)
                        else:
                            break
                    run.reverse()
                    # If barrel sits completely behind breech_min_x (tiny test box), allow full continuous run
                    if len(run) < 2:
                        run = [xs[-1]]
                        for xv in reversed(xs[:-1]):
                            if xv == run[-1] - 1:
                                run.append(xv)
                            else:
                                break
                        run.reverse()
                    score = (len(run) >= 3, run[-1], -abs(z - zc), len(run))
                    best_score = (
                        len(best_run) >= 3,
                        best_run[-1][0] if best_run else -1,
                        -abs(best_run[0][2] - zc) if best_run else -99,
                        len(best_run),
                    )
                    if score > best_score:
                        best_run = [(xv, y, z) for xv in run]
            if best_run:
                for p in best_run:
                    weapon_cells.add(p)
                barrels.append(
                    (
                        [best_run[0][0], best_run[0][1], best_run[0][2]],
                        [best_run[-1][0] + 1, best_run[0][1] + 1, best_run[0][2] + 1],
                        0,
                    )
                )

    if turret_y and not weapon_cells:
        raise ValueError("No rotating emitter lane for Studio")

    # 4. SENSOR cells (role=5): topmost cupola/optics cluster near turret crown
    sensor_cells: set[tuple[int, int, int]] = set()
    sensor_candidates = [
        (int(x), int(y), int(z))
        for x, y, z in occ
        if (int(x), int(y), int(z)) not in core_cells
        and (int(x), int(y), int(z)) not in engine_cells
        and (int(x), int(y), int(z)) not in weapon_cells
    ]
    # Grow a single optics cluster on the crown near the bearing. Isolated
    # antenna tips and a distant muzzle must not become separate sensors.
    candidates = set(sensor_candidates)
    if turret_y:
        candidates = {p for p in candidates if p[1] >= turret_y}
    def rank(p):
        return (abs(p[0] - piv_x) + abs(p[2] - zc) - p[1], -p[1], p)
    frontier = {min(candidates, key=rank)} if candidates else set()
    while frontier and len(sensor_cells) < 12:
        p = min(frontier, key=rank)
        frontier.remove(p)
        sensor_cells.add(p)
        for axis in range(3):
            for delta in (-1, 1):
                q = list(p)
                q[axis] += delta
                if tuple(q) in candidates and tuple(q) not in sensor_cells:
                    frontier.add(tuple(q))

    # Verify engine connectivity count for stats
    eng_check = np.zeros(dims, dtype=bool)
    for ix, iy, iz in engine_cells:
        eng_check[ix, iy, iz] = True
    _, eng_comps = ndimage.label(eng_check, structure=ndimage.generate_binary_structure(3, 1))

    # 5. Encode cells with CANONICAL finish codes from crates/voxel/src/unit.rs
    cell_records = []
    for x, y, z in occ:
        ix, iy, iz = int(x), int(y), int(z)
        if (ix, iy, iz) in core_cells:
            role = ROLE_CORE
            finish = FINISH_CORE
        elif (ix, iy, iz) in engine_cells:
            role = ROLE_ENGINE
            finish = FINISH_STEEL
        elif (ix, iy, iz) in weapon_cells:
            role = ROLE_WEAPON
            finish = FINISH_GUN
        elif (ix, iy, iz) in sensor_cells:
            role = ROLE_SENSOR
            finish = FINISH_OPTIC
        else:
            role = ROLE_ARMOUR
            finish = FINISH_PLATE
        code = (finish << 4) | role
        cell_records.append((ix, iy, iz, code))

    role_summary = {
        "armour": len(occ) - len(core_cells) - len(engine_cells) - len(weapon_cells) - len(sensor_cells),
        "core": len(core_cells),
        "engine": len(engine_cells),
        "engine_components": int(eng_comps),
        "weapon": len(weapon_cells),
        "sensor": len(sensor_cells),
    }
    return cell_records, (*best_origin, best_side), fuel_cell, barrels, role_summary


def audit_geometry(
    dims: tuple[int, int, int],
    turret_y: int,
    cell_records: list[tuple[int, int, int, int]],
    verts: np.ndarray,
    tris: list[tuple[int, int, int, int, int, int]],
) -> dict[str, float | int]:
    """Compute exact geometric invariants before writing VXM2."""
    if not tris:
        raise ValueError("Cannot compile VXM2 with zero triangles")
    tri_arr = np.array([(a, b, c) for a, b, c, *_ in tris], dtype=np.int64)
    owners = np.array([o for *_, o, _, _ in tris], dtype=np.int64)
    layers = np.array([lay for *_, lay, _ in tris], dtype=np.int64)
    flags = np.array([fl for *_, fl in tris], dtype=np.int64)

    cell_coords = np.array([(x, y, z) for x, y, z, _ in cell_records], dtype=np.float64)
    tp = verts[tri_arr, :3].astype(np.float64)  # (T, 3, 3)

    spans = tp.max(axis=1) - tp.min(axis=1)
    max_tri_span = float(spans.max())

    # Owner AABB violation check
    oc = cell_coords[owners]  # (T, 3)
    lo_err = np.maximum(0.0, oc[:, None, :] - tp)
    hi_err = np.maximum(0.0, tp - (oc[:, None, :] + 1.0))
    tri_out_err = np.maximum(lo_err, hi_err).max(axis=(1, 2))
    outside_owner_tris = int(np.sum(tri_out_err > 1e-3))
    max_outside_owner = float(tri_out_err.max())

    # Cross turret_y check
    if turret_y > 0:
        ymin = tp[:, :, 1].min(axis=1)
        ymax = tp[:, :, 1].max(axis=1)
        cross_turret_y = int(np.sum((ymin < turret_y - 1e-4) & (ymax > turret_y + 1e-4)))
        wrong_layer = int(np.sum(layers != (cell_coords[owners, 1] >= turret_y).astype(np.int64)))
    else:
        cross_turret_y = 0
        wrong_layer = int(np.sum(layers != 0))

    # Degenerate triangle area check
    e1 = tp[:, 1] - tp[:, 0]
    e2 = tp[:, 2] - tp[:, 0]
    areas = 0.5 * np.linalg.norm(np.cross(e1, e2), axis=1)
    degenerate_tris = int(np.sum(areas < 1e-8))

    # Orthonormality check |N·T|
    nrm = verts[:, 3:6].astype(np.float64)
    tan = verts[:, 8:11].astype(np.float64)
    nt = np.abs(np.sum(nrm * tan, axis=1))
    max_abs_nt = float(nt.max())
    min_n_len = float(np.linalg.norm(nrm, axis=1).min())
    min_t_len = float(np.linalg.norm(tan, axis=1).min())

    return {
        "max_tri_span": round(max_tri_span, 6),
        "outside_owner_tris": outside_owner_tris,
        "max_outside_owner_cells": round(max_outside_owner, 6),
        "cross_turret_y_tris": cross_turret_y,
        "wrong_layer_tris": wrong_layer,
        "degenerate_tris": degenerate_tris,
        "max_abs_nt": round(max_abs_nt, 6),
        "min_n_len": round(min_n_len, 6),
        "min_t_len": round(min_t_len, 6),
        "team_tint_tris": int(np.sum((flags & TEAM_TINT_FLAG) != 0)),
        "energy_shield_tris": int(np.count_nonzero(flags & ENERGY_SHIELD_FLAG)),
    }


def write_studio_scenes(
    out_dir: Path,
    dims: tuple[int, int, int],
    mm: int,
    turret_y: int,
    core_side: int,
    cell_records: list[tuple[int, int, int, int]],
    impact_at=(350, 180),
) -> None:
    """Write playable Studio `scene.ron` (showcase) and `duel.ron` (live combat + damage)."""
    scripts_dir = Path(__file__).resolve().parent
    if str(scripts_dir) not in sys.path:
        sys.path.insert(0, str(scripts_dir))
    import mesh_to_studio as mts

    nx, ny, nz = dims
    phys = bytearray(nx * ny * nz)
    for x, y, z, code in cell_records:
        phys[(z * ny + y) * nx + x] = code
    phys_bytes = bytes(phys)

    showcase = mts.scene(
        dims,
        core_side,
        phys_bytes,
        mm,
        False,
        [(208, 256, True, 2)],
        rotating_at=turret_y,
        battle=False,
    )
    (out_dir / "scene.ron").write_text(showcase, encoding="utf-8")

    duel = mts.scene(
        dims,
        core_side,
        phys_bytes,
        mm,
        False,
        [(148, 256, True, 0), (332, 256, False, 2)],
        rotating_at=turret_y,
        battle=True,
    )
    (out_dir / "duel.ron").write_text(duel, encoding="utf-8")
    for name, units in {
        "rear": [(208, 256, True, 0)],
        "rot90": [(208, 210, True, 0), (208, 302, False, 2)],
        "impact": [(impact_at[0], impact_at[1], True, 1)],
    }.items():
        text = mts.scene(dims, core_side, phys_bytes, mm, False, units,
                         rotating_at=turret_y, battle=name == "rot90")
        (out_dir / f"{name}.ron").write_text(text, encoding="utf-8")


def map_sizes(tex_size, emissive_size, maps):
    side = tex_size if emissive_size is None else emissive_size
    for value in (tex_size, side):
        if not isinstance(value, int) or not 16 <= value <= 4096 or value & (value - 1):
            raise ValueError("Texture side must be a power of two in [16, 4096]")
    sizes = {k: (side if k == "emissive" else tex_size) for k, v in maps.items() if v is not None}
    if bc_profile(sizes):
        return sizes
    if sum(s*s for s in sizes.values()) > MAX_TOTAL_TEX_PIXELS:
        raise ValueError("Texture pixel budget exceeded")
    return sizes


def bc_profile(sizes):
    s = sizes.get("albedo")
    return s in (2048,4096) and sizes == dict(albedo=s, normal=s, orm=s, emissive=256)


def check_qoi(blob):
    if len(blob) < 23 or not blob.startswith(QOI_MAGIC) or not blob.endswith(QOI_END):
        raise ValueError("Bad QOI signature or end marker")
    w, h, channels, space = struct.unpack_from(">IIBB", blob, 4)
    if w != h or not 16 <= w <= 4096 or w & (w-1) or channels not in (3, 4) or space > 1:
        raise ValueError("Bad QOI header")
    i, end, pixels = 14, len(blob)-8, 0
    while i < end:
        b = blob[i]
        pixels += b-191 if 192 <= b < 254 else 1
        i += 5 if b == 255 else 4 if b == 254 else 2 if 128 <= b < 192 else 1
    if i != end or pixels != w*h:
        raise ValueError("Bad QOI stream")
    return w*h


INTACT_COUNTS = struct.Struct("<II")
INTACT_TRI = np.dtype([("v", "<u4", 3), ("l", "u1"), ("f", "u1")])


def valid_areas(p):
    cross = np.cross(p[:, 1]-p[:, 0], p[:, 2]-p[:, 0])
    return (cross*cross).sum(1) >= 4e-16


def read_intact(data, offset, dims, split):
    """Validate the actual serialized f32 geometry, including the last split edge."""
    if offset < 0 or offset+8 > len(data):
        raise ValueError("Missing intact counts")
    nv, nt = INTACT_COUNTS.unpack_from(data, offset)
    start = offset+8
    end = start+48*nv+INTACT_TRI.itemsize*nt
    if (end > len(data) or nv > MAX_VERTS or nt > MAX_TRIS
            or bool(nv) != bool(nt) or (nt and nv < 3)):
        raise ValueError("Invalid intact extent")
    v = np.frombuffer(data, "<f4", 12*nv, start).reshape(nv, 12)
    t = np.frombuffer(data, INTACT_TRI, nt, start+nv*48)
    if not nv:
        return v, t, end
    n, tangent = v[:, 3:6], v[:, 8:11]
    if (not np.isfinite(v).all() or np.any(abs(v[:, 6:8]) > 65536)
            or np.any(v[:, :3] < -.001) or np.any(v[:, :3] > np.asarray(dims)+.001)
            or np.any(abs(v[:, 11]) != 1) or np.any(abs((n*tangent).sum(1)) >= .01)
            or any(np.any(abs(np.linalg.norm(a, axis=1)-1) >= .01) for a in (n, tangent))):
        raise ValueError("Invalid intact vertex")
    if t["v"].max() >= nv or t["f"].max() > (TEAM_TINT_FLAG | ENERGY_SHIELD_FLAG):
        raise ValueError("Invalid intact indices or flags")
    p = v[t["v"], :3]
    y = p[..., 1]
    upper = (y.min(1) >= split) & bool(split)
    if (np.any(t["l"] != upper) or (split and np.any(~upper & (y.max(1) > split)))):
        raise ValueError("Invalid intact turret split")
    if not (valid_areas(p).all() and valid_areas(p.astype(float)).all()):
        raise ValueError("Degenerate intact triangle")
    return v, t, end


def intact_block(pos, normals, uv, tan, faces, flags, dims, split):
    """Build a rigid mesh in cell units. Keep UV seams and sharp normals when indexing."""
    flags = np.asarray(flags)
    if (flags.shape != (len(faces),) or flags.dtype.kind not in "iu"
            or np.any(flags < 0) or np.any(flags > (TEAM_TINT_FLAG | ENERGY_SHIELD_FLAG))):
        raise ValueError("Invalid intact flags")
    n = normals / np.maximum(1e-12, np.linalg.norm(normals, axis=1, keepdims=True))
    tangent = _orthonormalize_tangents_batch(n, tan[:, :3], tan[:, 3])
    tri = np.column_stack((pos, n, uv, tangent))[faces].astype(float)
    # Resolve mirrored seams per primitive, just as on the sliced surface.
    for i in np.flatnonzero(np.ptp(tri[..., 11], axis=1)):
        a, b, c = tri[i]
        u, v = b[6:8]-a[6:8], c[6:8]-a[6:8]
        orient = np.dot(np.cross(b[:3]-a[:3], c[:3]-a[:3]), a[3:6]+b[3:6]+c[3:6])
        sign = -np.sign((u[0]*v[1]-u[1]*v[0])*orient)
        tri[i, :, 11] = sign or np.sign(a[11]+b[11]+c[11])
    y = tri[..., 1]
    crossing = (y.min(1) < split) & (y.max(1) > split) & bool(split)
    pieces, materials = [], []
    for i in np.flatnonzero(crossing):
        for upper in (False, True):
            poly = clip_polygon_plane(list(tri[i]), 1, split, upper)
            for j in range(2, len(poly)):
                pieces.append((poly[0], poly[j-1], poly[j]))
                materials.append(flags[i])
    if pieces:
        tri = np.concatenate((tri[~crossing], pieces))
        flags = np.concatenate((flags[~crossing], materials))
    tri = tri.astype("<f4")
    p = tri[..., :3]
    keep = valid_areas(p) & valid_areas(p.astype(float))
    tri = tri[keep]
    if not len(tri):
        raise ValueError("No intact geometry")
    flat = np.ascontiguousarray(tri.reshape(-1, 12))
    flat[flat == 0] = 0  # Canonicalize signed zero before bytewise welding.
    _, first, indices = np.unique(flat.view("V48"), return_index=True, return_inverse=True)
    vertices = flat[first]
    records = np.empty(len(tri), INTACT_TRI)
    records["v"] = indices.reshape(-1, 3)
    records["l"] = (tri[..., 1].min(1) >= split) & bool(split)
    records["f"] = flags[keep]
    block = INTACT_COUNTS.pack(len(vertices), len(records))+vertices.tobytes()+records.tobytes()
    read_intact(block, 0, dims, split)
    return block


def intact_stats(stats, block):
    nv, nt = INTACT_COUNTS.unpack_from(block)
    stats.update(version=3, intact_verts=nv, intact_tris=nt)
    stats["sections"].update(intact_counts=8, intact_vertices=48*nv, intact_triangles=14*nt)


def append_intact_frames(v2, blocks):
    """Upgrade a verified v2 prefix. Frame dimensions come from each CSR header."""
    if len(v2) < 22 or v2[:5] != b"VXM2\x02" or not blocks or len(blocks) != v2[9]:
        raise ValueError("Expected one intact block per v2 frame")
    offset = 22
    for _ in range(2):
        offset += 1+v2[offset]
    for _ in range(5):
        offset += 4+struct.unpack_from("<I", v2, offset)[0]
    vertices = triangles = 0
    for i, block in enumerate(blocks):
        x, y, z, cells = struct.unpack_from("<BBBH", v2, offset)
        offset += 5+5*cells
        for stride in (48, 16):
            offset += 4+stride*struct.unpack_from("<I", v2, offset)[0]
        v, t, end = read_intact(block, 0, (x, y, z), v2[8] if i == 0 else 0)
        vertices += len(v)
        triangles += len(t)
        if vertices > MAX_PACK_VERTS or triangles > MAX_PACK_TRIS:
            raise ValueError("Aggregate intact budget exceeded")
        if end != len(block):
            raise ValueError("Trailing intact bytes")
    if offset != len(v2) or offset+sum(map(len, blocks)) > MAX_VXM_BYTES:
        raise ValueError("Invalid v3 frame extent")
    return b"".join((b"VXM2\x03", memoryview(v2)[5:], *blocks))


@dataclass
class MeshFrame:
    """One local cell grid, its damage mesh and optional serialized intact mesh."""
    dims: tuple[int, int, int]
    cell_records: list[tuple[int, int, int, int]]
    verts: np.ndarray
    tris: list[tuple[int, int, int, int, int, int]]
    intact: bytes | None = None


def write_vxm2(
    out_path: Path,
    mm: int,
    turret_y: int,
    emissive_strength: float,
    roughness_scale: float,
    metallic_scale: float,
    title: str,
    callsign: str,
    albedo_qoi: bytes,
    normal_qoi: bytes,
    orm_qoi: bytes,
    emissive_qoi: bytes,
    dims: tuple[int, int, int],
    cell_records: list[tuple[int, int, int, int]],
    verts: np.ndarray,
    tris: list[tuple[int, int, int, int, int, int]],
    *, burned_orm=None, intact=None,
) -> None:
    frame = MeshFrame(dims, cell_records, verts, tris, intact)
    write_vxm2_frames(out_path, mm, turret_y, emissive_strength, roughness_scale,
                      metallic_scale, title, callsign, albedo_qoi, normal_qoi,
                      orm_qoi, emissive_qoi, [frame], burned_orm=burned_orm)


def _write_sliced(buf, frame, turret_y, version):
    dims, cell_records, verts, tris = frame.dims, frame.cell_records, frame.verts, frame.tris
    nx, ny, nz = dims
    if not 0 < min(dims) <= max(dims) <= MAX_DIM or not 0 <= turret_y < ny:
        raise ValueError("Invalid grid or turret split")
    if (not 0 < len(cell_records) < 65535 or not 3 <= len(verts) <= MAX_VERTS
            or not 0 < len(tris) <= MAX_TRIS):
        raise ValueError("Invalid frame counts")
    if (verts.shape != (len(verts), 12) or not np.isfinite(verts).all()
            or not np.all(np.abs(verts[:, 11]) == 1)):
        raise ValueError("Invalid vertex attributes or tangent handedness")
    seen = set()
    buf += struct.pack("<BBBH", nx, ny, nz, len(cell_records))
    for x, y, z, code in cell_records:
        idx = (z * ny + y) * nx + x
        if (not (0 <= x < nx and 0 <= y < ny and 0 <= z < nz) or idx in seen
                or not 1 <= code >> 4 <= 15 or not 1 <= code & 15 <= 5):
            raise ValueError("Invalid or duplicate cell")
        seen.add(idx)
        buf += struct.pack("<IB", idx, code)

    buf += struct.pack("<I", len(verts))
    buf += verts.astype("<f4").tobytes()

    buf += struct.pack("<I", len(tris))
    for v0, v1, v2, owner, layer, tflags in tris:
        allowed = TEAM_TINT_FLAG | (ENERGY_SHIELD_FLAG if version >= 2 else 0)
        if (tflags & ~allowed or min(v0, v1, v2) < 0 or max(v0, v1, v2) >= len(verts)
                or not 0 <= owner < len(cell_records)
                or layer != int(turret_y > 0 and cell_records[owner][1] >= turret_y)):
            raise ValueError("Bad triangle flags, index, owner or layer")
        buf += struct.pack("<IIIHBB", v0, v1, v2, owner, layer, tflags)


def write_vxm2_frames(
    out_path: Path,
    mm: int,
    turret_y: int,
    emissive_strength: float,
    roughness_scale: float,
    metallic_scale: float,
    title: str,
    callsign: str,
    albedo_qoi: bytes,
    normal_qoi: bytes,
    orm_qoi: bytes,
    emissive_qoi: bytes,
    frames: list[MeshFrame],
    *, burned_orm=None,
) -> None:
    """One shared material set, all sliced frames, then all intact frames.

    Rust derives the owner CSR offsets and stable ordering from the owner IDs.
    """
    if not 1 <= len(frames) <= 255 or mm not in ALLOWED_MM:
        raise ValueError("Invalid frame count or pitch")
    if (sum(math.prod(f.dims) for f in frames) > MAX_VOLUME
            or sum(len(f.verts) for f in frames) > MAX_PACK_VERTS
            or sum(len(f.tris) for f in frames) > MAX_PACK_TRIS):
        raise ValueError("Aggregate frame budget exceeded")
    blocks = [f.intact for f in frames if f.intact is not None]
    if blocks and len(blocks) != len(frames):
        raise ValueError("Missing intact frame")
    if not (0 <= roughness_scale <= 2 and 0 <= metallic_scale <= 2
            and 0 <= emissive_strength <= MAX_EMISSIVE_STRENGTH):
        raise ValueError("Invalid material scales")
    t_bytes = _validate_label(title, "title")
    c_bytes = _validate_label(callsign, "callsign")

    blobs = (albedo_qoi, normal_qoi, orm_qoi, emissive_qoi)
    if burned_orm is None:
        if blocks:
            raise ValueError("Intact frames require v2 BC textures")
        version = 1
        if not albedo_qoi:
            raise ValueError("Missing albedo QOI")
        if sum(check_qoi(blob) for blob in blobs if blob) > MAX_TOTAL_TEX_PIXELS:
            raise ValueError("Total texture pixels exceed budget")
    else:
        version = 2
        from aaa_bc import read_ktx, texture_profile
        spec = texture_profile(albedo_qoi)
        if check_qoi(emissive_qoi) != 256**2:
            raise ValueError("Invalid v2 emissive palette")
        blobs += (burned_orm,)
        for name, blob in zip(("albedo","normal","orm","emissive","burned_orm"),blobs):
            if name != "emissive":
                read_ktx(name, blob, side=spec[name][1])

    buf = bytearray()
    flags = 1 if len(emissive_qoi) > 0 else 0
    buf += VXM2_MAGIC
    buf += struct.pack("<BBHBB", version, flags, mm, turret_y, len(frames))
    buf += struct.pack("<fff", emissive_strength, roughness_scale, metallic_scale)

    buf.append(len(t_bytes))
    buf += t_bytes
    buf.append(len(c_bytes))
    buf += c_bytes

    for blob in blobs:
        buf += struct.pack("<I", len(blob))
        buf += blob

    for i, frame in enumerate(frames):
        _write_sliced(buf, frame, 0 if i else turret_y, version)
    if blocks:
        buf = append_intact_frames(buf, blocks)
    if len(buf) > MAX_VXM_BYTES:
        raise ValueError(f"Compiled VXM2 size {len(buf)} exceeds {MAX_VXM_BYTES} byte limit")

    out_path.write_bytes(bytes(buf))


def main() -> int:
    ap = argparse.ArgumentParser(description="Compile GLB + 2K PBR maps into VXM2 + voxel body.")
    ap.add_argument("--glb", type=Path, required=True)
    ap.add_argument("--albedo", type=Path, required=True)
    ap.add_argument("--normal", type=Path, default=None)
    ap.add_argument("--orm", type=Path, default=None)
    ap.add_argument("--emissive", type=Path, default=None)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--title", default="T-3000 BEHEMOTH")
    ap.add_argument("--callsign", default="BHM-3K")
    ap.add_argument("--mm", type=int, default=200)
    ap.add_argument("--target-length", type=float, default=6.6, help="Target X length in metres (scales GLB uniformly)")
    ap.add_argument("--turret-y-frac", type=float, default=0.52, help="Split plane Y fraction (0 to disable)")
    ap.add_argument("--turret-y-glb", type=float, default=None, help="Exact split plane Y in GLB metres (overrides --turret-y-frac)")
    ap.add_argument("--turret-pivot-x", type=float, default=None, help="Authored turret bearing pivot X in GLB metres")
    ap.add_argument("--turret-pivot-z", type=float, default=None, help="Authored turret bearing pivot Z in GLB metres")
    ap.add_argument("--tex-size", type=int, default=1024, help="Power-of-two texture resolution (2048/4096 use BC with 256px emission)")
    ap.add_argument("--emissive-strength", type=float, default=4.5)
    ap.add_argument("--roughness-scale", type=float, default=1.0)
    ap.add_argument("--metallic-scale", type=float, default=1.0)
    ap.add_argument("--no-slice", action="store_true", help="Diagnostic only: skip voxel-plane slicing")
    ap.add_argument("--intact", action="store_true", help="Append a VXM2 v3 intact frame to a BC package")
    ap.add_argument("--emissive-size", type=int, help="Override emissive side, defaults to 256 for intact BC packages or --tex-size for QOI")
    stats = compile_model(**vars(ap.parse_args()))
    if "audit" not in stats:
        print(json.dumps(stats, indent=2))
    else:
        print(f"[OK] VXM2 compiled: {stats['title']}, {stats['cells']} cells, "
              f"{stats['sliced_tris']} tris, pivot error (m) {stats['pivot_error_m']}, "
              f"{stats['vxm_bytes']} bytes")
    return 0


def refine_orm_blocks(samples, blocks):
    """Reduce mode-6 outliers where one colour line spans several materials."""
    import aaa_bc
    aaa_bc.refine_bc7_blocks(samples, blocks)


def refine_orm_level(blob, source):
    """Refit the full-resolution BC7 map while keeping its mip chain intact."""
    import zstandard as zstd
    offset, count, size = struct.unpack_from("<3Q", blob, 80)
    side = aaa_bc.texture_profile(blob)["orm"][1]
    if offset+count != len(blob) or size != side**2:
        raise ValueError("Expected the V8 KTX2 base level at the end of the file")
    raw = zstd.ZstdDecompressor().decompress(blob[offset:], max_output_size=size)
    blocks = np.frombuffer(raw, "<u8").reshape(-1, 2).copy()
    with Image.open(source) as image:
        rgb = np.asarray(image.convert("RGB"))
    samples = rgb.reshape(side//4,4,side//4,4,3).transpose(0,2,1,3,4).reshape(-1,16,3)
    for start in range(0, len(blocks), 32768):
        refine_orm_blocks(samples[start:start+32768], blocks[start:start+32768])
    frame = zstd.ZstdCompressor(level=12, write_checksum=True).compress(blocks.tobytes())
    header = bytearray(blob[:offset])
    struct.pack_into("<Q", header, 88, len(frame))
    return bytes(header)+frame


def model_scale(bmin, bmax, target_length, cell_m, turret_y_glb, authored_metres,
                turret_y_frac=.52):
    """Match the requested length, aligning an authored bearing relative to ground."""
    ext = bmax - bmin
    scale_m = target_length / max(float(ext[0]), 1e-4)

    if authored_metres:
        if (turret_y_glb is None or abs(float(bmin[1])) > .004
                or abs(float(ext[0])-target_length) > .015):
            raise ValueError("Authored scale or contact patch mismatch")
        turret_y = round(turret_y_glb / cell_m)
        scale_m = 1.
    elif turret_y_glb is not None:
        h_split = float(turret_y_glb) - float(bmin[1])
        if h_split <= 1e-4 or turret_y_glb >= float(bmax[1]):
            raise ValueError(f"--turret-y-glb={turret_y_glb} must be inside the model")
        ty_raw = h_split * scale_m / cell_m
        turret_y = max(1, int(round(ty_raw)))
        # Snap isotropic scale_m so turret_y_glb maps to EXACT integer turret_y (0.000 cell split error!)
        snapped_scale = (turret_y * cell_m) / h_split
        if not 0.85 * scale_m <= snapped_scale <= 1.15 * scale_m:
            raise ValueError("Cannot align turret bearing at this pitch within 15% of requested scale")
        scale_m = snapped_scale
    else:
        ny_est = max(4, int(math.ceil(float(ext[1]) * scale_m / cell_m + 0.02)))
        turret_y = int(round(ny_est * turret_y_frac)) if turret_y_frac > 0.0 else 0

    return scale_m, turret_y


def compile_model(glb: Path, albedo: Path, out: Path, *, normal=None, orm=None, emissive=None,
                  title="T-3000 BEHEMOTH", callsign="BHM-3K", mm=200, target_length=6.6,
                  turret_y_frac=.52, turret_y_glb=None, turret_pivot_x=None, turret_pivot_z=None,
                  tex_size=1024, emissive_size=None, emissive_strength=4.5,
                  roughness_scale=1., metallic_scale=1., no_slice=False, intact=False,
                  authored_metres=False, role_override=None, impact_at=(350, 180), reference_glb=None) -> dict:
    """Compile a one-frame v1 QOI or v2/v3 BC package. Diagnostic slicing never writes files."""
    manual_y = turret_y_glb
    maps = dict(albedo=albedo, normal=normal, orm=orm, emissive=emissive)
    if intact and emissive_size is None:
        emissive_size = 256
    sizes = map_sizes(tex_size, emissive_size, maps)
    if intact and not bc_profile(sizes):
        raise ValueError("Intact frames require 2048 or 4096 PBR maps and 256px emission")
    if albedo is None:
        raise ValueError("Albedo is required")
    if any(v is not None and not math.isfinite(v) for v in (turret_y_glb, turret_pivot_x, turret_pivot_z)):
        raise ValueError("Non-finite bearing")
    if mm not in ALLOWED_MM:
        raise ValueError(f"--mm must be one of {ALLOWED_MM}, got {mm}")
    if not math.isfinite(target_length) or target_length <= 0:
        raise ValueError("Target length must be finite and positive")
    if not 0 <= turret_y_frac < 1:
        raise ValueError("Invalid turret split fraction")
    for path in maps.values():
        if path is not None and not Path(path).is_file():
            raise FileNotFoundError(path)
    out = Path(out)
    _validate_label(title, "title")
    _validate_label(callsign, "callsign")

    pos, nrm, uv, tan, faces, face_layers, face_flags, detected_pivot = load_glb_merged(glb)
    weld_reference = None
    if reference_glb is not None:
        rp,rn,ru,rt,rf,rl,flags,pivot = load_glb_merged(reference_glb)
        if not (np.array_equal(rp[rf],pos[faces]) and np.array_equal(rl,face_layers)
                and np.array_equal(flags,face_flags) and np.array_equal(pivot,detected_pivot)):
            raise ValueError("Reference position, bearing or face ownership changed")
        weld_reference = rn,ru,rt,rf

    bmin = pos.min(axis=0)
    bmax = pos.max(axis=0)
    ext = bmax - bmin
    cell_m = mm / 1000.0
    # Resolve authored turret split plane Y and align isotropic scale so Z_SPLIT lands EXACTLY on integer turret_y!
    if turret_y_glb is None and turret_y_frac > 0.0 and detected_pivot is not None and detected_pivot[1] > float(bmin[1]) + 1e-3:
        turret_y_glb = detected_pivot[1]

    scale_m, turret_y = model_scale(bmin, bmax, target_length, cell_m, turret_y_glb,
                                    authored_metres, turret_y_frac)

    # Resolve authored turret bearing pivot (X, Z) in GLB metres so (nx/2, nz/2) aligns EXACTLY with pivot!
    has_turret = turret_y > 0
    if turret_pivot_x is not None:
        piv_x = float(turret_pivot_x)
    elif has_turret and detected_pivot is not None:
        piv_x = float(detected_pivot[0])
    else:
        piv_x = 0.5 * float(bmin[0] + bmax[0])

    if turret_pivot_z is not None:
        piv_z = float(turret_pivot_z)
    elif has_turret and detected_pivot is not None:
        piv_z = float(detected_pivot[2])
    else:
        piv_z = 0.5 * float(bmin[2] + bmax[2])

    dx_lo = max(0.0, (piv_x - float(bmin[0])) * scale_m / cell_m)
    dx_hi = max(0.0, (float(bmax[0]) - piv_x) * scale_m / cell_m)
    dz_lo = max(0.0, (piv_z - float(bmin[2])) * scale_m / cell_m)
    dz_hi = max(0.0, (float(bmax[2]) - piv_z) * scale_m / cell_m)

    nx = max(4, int(math.ceil(2.0 * max(dx_lo, dx_hi) + 0.04)))
    ny = max(4, int(math.ceil(float(ext[1]) * scale_m / cell_m + 0.02)))
    nz = max(4, int(math.ceil(2.0 * max(dz_lo, dz_hi) + 0.04)))
    if turret_y >= ny:
        ny = turret_y + 1

    if authored_metres:
        ny = math.ceil(float(bmax[1])/cell_m + .04)
    dims = (nx, ny, nz)
    if max(dims) > MAX_DIM or (nx * ny * nz) > MAX_VOLUME:
        raise ValueError(
            f"Centered grid {dims} (vol={nx*ny*nz}) exceeds engine Studio limits (max_dim={MAX_DIM}, max_vol={MAX_VOLUME})"
        )

    pos_cells = np.empty_like(pos, dtype=np.float64)
    pos_cells[:, 0] = (pos[:, 0] - piv_x) * scale_m / cell_m + nx * 0.5
    ground_y = 0. if authored_metres else float(bmin[1])
    pos_cells[:, 1] = (pos[:, 1] - ground_y) * scale_m / cell_m
    pos_cells[:, 2] = (pos[:, 2] - piv_z) * scale_m / cell_m + nz * 0.5
    for a, d in enumerate(dims):
        pos_cells[:, a] = np.clip(pos_cells[:, a], 0.0, float(d) - 1e-5)

    if authored_metres:
        pos_cells[np.abs(pos_cells[:, 1]-turret_y) < 1e-6, 1] = turret_y

    ext_m = np.array([float(ext[0]) * scale_m, float(ext[1]) * scale_m, float(ext[2]) * scale_m], dtype=np.float64)
    pivot_x_cells = nx * 0.5
    pivot_z_cells = nz * 0.5
    # Verify mapped pivot coordinates vs Rust root_centre = (nx*0.5, 0, nz*0.5)
    # Measure the actual GLB bearing, independently of CLI overrides.
    pivot_error_m = None
    if has_turret and detected_pivot is not None:
        dx, dy, dz = detected_pivot
        pivot_error_m = math.hypot((dx - piv_x) * scale_m, (dz - piv_z) * scale_m,
                                  (dy - ground_y) * scale_m - turret_y * cell_m)
        if not math.isfinite(pivot_error_m) or pivot_error_m >= .01:
            raise ValueError(f"GLB turret bearing misses engine pivot by {pivot_error_m:.5f} m")

    occ, _grid, out_verts, out_tris = voxelize_and_assign(
        pos_cells,
        nrm,
        uv,
        tan,
        faces,
        face_layers,
        face_flags,
        dims,
        turret_y,
        slice_to_cells=not no_slice,
        weld_reference=weld_reference,
    )
    cell_records, core_box, fuel_cell, barrels, role_summary = assign_roles_and_finishes(
        occ, dims, turret_y, pivot_x_cell=pivot_x_cells
    )

    if role_override:
        from scipy.ndimage import label
        custom, core, fuel_cell, barrels = role_override(occ, dims, turret_y)
        if (core != core_box or [c[:3] for c in custom] != [c[:3] for c in cell_records]
                or any((a[3] % 16 == ROLE_CORE) != (b[3] % 16 == ROLE_CORE)
                       for a, b in zip(custom, cell_records))):
            raise ValueError("Role override changed owner order, occupancy or core")
        cell_records = custom
        grid = np.zeros(dims, np.uint8)
        for x, y, z, code in custom:
            grid[x, y, z] = code % 16
        for role, name in enumerate(("armour", "core", "engine", "weapon", "sensor"), 1):
            role_summary[name] = int((grid == role).sum())
        if label(grid == ROLE_ENGINE)[1] != 1 or grid[tuple(fuel_cell)] != ROLE_ENGINE:
            raise ValueError("Invalid engine or fuel")
        role_summary["engine_components"] = 1
        if len(barrels) != 1 or label(grid == ROLE_WEAPON)[1] != 1:
            raise ValueError("Expected one connected bore")
        (x,y,z), end, axis = barrels[0]
        if (axis != 0 or y < turret_y or end[0] <= x or end[0] > nx or
                not np.all(grid[x:end[0], y, z] == ROLE_WEAPON)):
            raise ValueError("Invalid barrel path")

    audit = audit_geometry(dims, turret_y, cell_records, out_verts, out_tris)
    if no_slice:
        return audit
    if audit["outside_owner_tris"] != 0:
        raise ValueError(
            f"Preflight failed: {audit['outside_owner_tris']} triangles outside owner cell "
            f"(max={audit['max_outside_owner_cells']} cells)"
        )
    if audit["degenerate_tris"] != 0:
        raise ValueError(f"Preflight failed: {audit['degenerate_tris']} degenerate triangles")
    if audit["cross_turret_y_tris"] != 0:
        raise ValueError(f"Preflight failed: {audit['cross_turret_y_tris']} triangles cross turret_y={turret_y}")
    if audit["wrong_layer_tris"] != 0:
        raise ValueError(f"Preflight failed: {audit['wrong_layer_tris']} triangles have layer/owner mismatch")
    if audit["max_tri_span"] > 1.001:
        raise ValueError(f"Preflight failed: max_tri_span={audit['max_tri_span']} > 1.001")
    if audit["min_n_len"] < .99 or audit["min_t_len"] < .99:
        raise ValueError("Degenerate normal or tangent")
    if audit["max_abs_nt"] >= 0.01:
        raise ValueError(f"Preflight failed: max |N·T| = {audit['max_abs_nt']} >= 0.01")

    # Encode PBR maps as QOI using space-aware resampling
    def encode(name):
        if name not in sizes:
            return b""
        with Image.open(maps[name]) as image:
            return encode_qoi(image, sizes[name], channels=4 if name == "albedo" else 3,
                              mode={"normal": "normal", "orm": "linear"}.get(name, "srgb"))

    burned = None
    if bc_profile(sizes):
        import aaa_bc
        packed = aaa_bc.encode(maps, side=tex_size)
        albedo_qoi, normal_qoi, orm_qoi, burned = (packed[k] for k in aaa_bc.PROFILE)
        emissive_qoi = encode("emissive")
        sizes["burned_orm"] = tex_size//2
    else:
        albedo_qoi, normal_qoi, orm_qoi, emissive_qoi = map(encode, maps)
    out.mkdir(parents=True, exist_ok=True)
    vxm_path = out / "model.vxm"
    block = intact_block(pos_cells, nrm, uv, tan, faces, face_flags, dims, turret_y) if intact else None
    write_vxm2(
        vxm_path,
        mm,
        turret_y,
        emissive_strength,
        roughness_scale,
        metallic_scale,
        title,
        callsign,
        albedo_qoi,
        normal_qoi,
        orm_qoi,
        emissive_qoi,
        dims,
        cell_records,
        out_verts,
        out_tris, burned_orm=burned, intact=block,
    )
    write_studio_scenes(out, dims, mm, turret_y, core_box[3], cell_records, impact_at)

    stats = {
        "format": "VXM2", "version": 2 if burned else 1,
        "title": title,
        "callsign": callsign,
        "mm": mm,
        "dims": list(dims),
        "envelope_m": [round(float(x), 3) for x in ext_m],
        "turret_y": turret_y,
        "turret_pivot_glb": [round(piv_x, 4), round(float(turret_y_glb), 4) if turret_y_glb is not None else None, round(piv_z, 4)],
        "turret_pivot_cells": [round(pivot_x_cells, 4), turret_y, round(pivot_z_cells, 4)],
        "pivot_error_m": round(pivot_error_m, 6) if pivot_error_m is not None else None,
        "measured_pivot_glb": list(detected_pivot) if detected_pivot is not None else None,
        "manual_pivot_glb": [turret_pivot_x, manual_y, turret_pivot_z],
        "scale_m": scale_m,
        "ground_y": ground_y,
        "map_sizes": sizes,
        "decoded_bytes": {k: 4*s*s for k, s in sizes.items()},
        "mip_bytes": {k: 4*((4*s*s-1)//3) for k, s in sizes.items()},
        "cells": len(cell_records),
        "roles": role_summary,
        "core": list(core_box),
        "fuel": list(fuel_cell),
        "barrels": barrels,
        "input_tris": int(len(faces)),
        "sliced_verts": int(len(out_verts)),
        "sliced_tris": int(len(out_tris)),
        "audit": audit,
        "tex_size": tex_size,
        "emissive_strength": emissive_strength,
        "roughness_scale": roughness_scale,
        "metallic_scale": metallic_scale,
        "qoi_bytes": {
            "albedo": len(albedo_qoi),
            "normal": len(normal_qoi),
            "orm": len(orm_qoi),
            "emissive": len(emissive_qoi),
        },
        "vxm_bytes": vxm_path.stat().st_size,
    }
    if burned:
        stats["decoded_bytes"].update({k: max(sizes[k], 4)**2 for k in aaa_bc.PROFILE})
        stats["mip_bytes"].update({k:aaa_bc.mip_bytes(sizes[k]) for k in aaa_bc.PROFILE})
        packed_sizes = stats.pop("qoi_bytes")
        packed_sizes["burned_orm"] = len(burned)
        stats["texture_bytes"] = packed_sizes
    stats["sections"] = {
        "header": (57 if burned else 53) + len(title.encode()) + len(callsign.encode()),
        "cells": 5*len(cell_records), "vertices": 48*len(out_verts),
        "triangles": 16*len(out_tris), **stats["texture_bytes" if burned else "qoi_bytes"],
    }
    if block is not None:
        intact_stats(stats, block)
    if sum(stats["sections"].values()) != stats["vxm_bytes"]:
        raise ValueError("VXM2 section accounting mismatch")
    (out / "stats.json").write_text(json.dumps(stats, indent=2), encoding="utf-8")
    return stats


if __name__ == "__main__":
    raise SystemExit(main())
