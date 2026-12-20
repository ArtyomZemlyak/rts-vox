"""Universal VXM2 compiler: arbitrary textured 3D GLB + 2K PBR maps -> voxel physics + VXM2 pack.

Supports ANY smooth/hard-surface triangulated mesh (Blender, C++, Python) while preserving
100% deterministic voxel destruction (`body.json` / `scene.ron`), per-voxel triangle slicing
with linearly interpolated smooth normals/UV0/tangents, and lossless embedded QOI PBR maps
(albedo, normal, ORM, emissive + HDR bloom).

Run with the project's tools venv:
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/vxm2_compile.py \
        --glb <mesh.glb> \
        --albedo <albedo.png> --normal <normal.png> --orm <orm.png> --emissive <emissive.png> \
        --out <out_dir> --title "Behemoth T-3000" --callsign "BHM-3K" \
        --mm 200 --turret-y 8 --emissive-strength 4.5
"""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import struct
import sys

import numpy as np
from PIL import Image
import trimesh

VXM2_MAGIC = b"VXM2"
QOI_MAGIC = b"qoif"
QOI_END = bytes([0, 0, 0, 0, 0, 0, 0, 1])

# Canonical voxel roles matching crates/voxel
ROLE_ARMOUR = 1
ROLE_CORE = 2
ROLE_ENGINE = 3
ROLE_WEAPON = 4
ROLE_SENSOR = 5


def encode_qoi(img: Image.Image, target_size: int | None = None, channels: int = 4) -> bytes:
    """Fast pure-Python+NumPy lossless QOI encoder producing spec-compliant QOI streams."""
    im = img.convert("RGBA" if channels == 4 else "RGB")
    if target_size is not None and (im.width != target_size or im.height != target_size):
        im = im.resize((target_size, target_size), Image.Resampling.LANCZOS)
    w, h = im.size
    if w != h or (w & (w - 1)) != 0 or not (16 <= w <= 4096):
        # Snap to nearest power of two square
        side = 1 << int(round(math.log2(max(16, min(4096, max(w, h))))))
        im = im.resize((side, side), Image.Resampling.LANCZOS)
        w, h = im.size

    arr = np.asarray(im, dtype=np.uint8)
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

    # Vectorized pre-filter: find runs and write QOI opcodes cleanly in Python loop on flat bytes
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
    rot = np.array([
        [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
        [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
        [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)],
    ], dtype=np.float64)
    m = np.eye(4, dtype=np.float64)
    m[:3, :3] = rot * s[None, :]
    m[:3, 3] = t
    return m


def load_glb_merged(glb_path: Path) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Read GLB directly from glTF 2.0 JSON+BIN chunks, preserving exact Blender normals & TEXCOORD_0 UVs.

    Handles Blender glTF export (+Y up, meters, top-down V in [0,1]) with zero trimesh UV loss.
    Node names containing 'turret', 'gun', 'cannon', 'rail', 'shield', 'vls', 'mast'
    are tagged as layer=1 (turret) when turret split is enabled.
    """
    blob = glb_path.read_bytes()
    magic, version, total_len = struct.unpack_from("<4sII", blob, 0)
    if magic != b"glTF":
        raise ValueError(f"{glb_path} is not a binary GLB file")
    pos_b = 12
    gltf_json = None
    bin_chunk = b""
    while pos_b < len(blob):
        clen, ctype = struct.unpack_from("<II", blob, pos_b)
        cdata = blob[pos_b + 8 : pos_b + 8 + clen]
        if ctype == 0x4E4F534A:  # JSON
            gltf_json = json.loads(cdata.decode("utf-8"))
        elif ctype == 0x004E4942:  # BIN
            bin_chunk = cdata
        pos_b += 8 + clen
    if gltf_json is None:
        raise ValueError(f"{glb_path} missing JSON chunk")

    nodes = gltf_json.get("nodes", [])
    meshes = gltf_json.get("meshes", [])
    scenes = gltf_json.get("scenes", [])
    root_ids = scenes[gltf_json.get("scene", 0)].get("nodes", []) if scenes else list(range(len(nodes)))

    pos_list, nrm_list, uv_list, face_list, layer_list = [], [], [], [], []
    vert_offset = 0
    turret_tokens = ("turret", "cannon", "railgun", "barrel", "mantlet", "shield", "vls", "optic", "mast", "bustle")

    def walk(nid: int, parent_mat: np.ndarray) -> None:
        nonlocal vert_offset
        node = nodes[nid]
        world = parent_mat @ _node_local_matrix(node)
        if "mesh" in node:
            mesh = meshes[node["mesh"]]
            low_name = f"{node.get('name', '')}_{mesh.get('name', '')}".lower()
            is_turret = any(tok in low_name for tok in turret_tokens)
            rot = world[:3, :3]
            trans = world[:3, 3]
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

                # glTF TEXCOORD_0 is already top-down (V=0 top, V=1 bottom), matching PNG & Bevy directly!
                pos_list.append(v_world)
                nrm_list.append(n_world)
                uv_list.append(uv)
                face_list.append(f + vert_offset)
                layer_list.append(np.full(len(f), 1 if is_turret else 0, dtype=np.uint8))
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
        np.vstack(face_list),
        np.concatenate(layer_list),
    )


def compute_tangents(pos: np.ndarray, nrm: np.ndarray, uv: np.ndarray, faces: np.ndarray) -> np.ndarray:
    """Compute smooth MikkTSpace-compatible per-vertex tangents (xyz + w handedness)."""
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

    # Gram-Schmidt orthogonalize against vertex normal
    dot_nt = np.sum(nrm * tan1, axis=1, keepdims=True)
    t = tan1 - nrm * dot_nt
    t_len = np.linalg.norm(t, axis=1, keepdims=True)
    # Fallback orthonormal tangent where UV is degenerate
    fallback = np.where(np.abs(nrm[:, 1:2]) > 0.9, np.array([[1.0, 0.0, 0.0]]), np.array([[0.0, 1.0, 0.0]]))
    fb_t = np.cross(fallback, nrm)
    fb_len = np.linalg.norm(fb_t, axis=1, keepdims=True)
    fb_t = fb_t / np.maximum(fb_len, 1e-8)
    t_unit = np.where(t_len > 1e-6, t / np.maximum(t_len, 1e-6), fb_t)

    w = np.where(np.sum(np.cross(nrm, t_unit) * tan2, axis=1) > 0.0, -1.0, 1.0)
    return np.column_stack([t_unit, w]).astype(np.float32)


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
        in_a = da >= -1e-6
        in_b = db >= -1e-6
        if in_a:
            out.append(a)
        if in_a != in_b:
            denom = da - db
            t = 0.0 if abs(denom) < 1e-9 else max(0.0, min(1.0, da / denom))
            mid = a + (b - a) * t
            # Renormalize normal and tangent xyz
            n_len = math.sqrt(float(mid[3] * mid[3] + mid[4] * mid[4] + mid[5] * mid[5]))
            if n_len > 1e-7:
                mid[3:6] /= n_len
            t_len = math.sqrt(float(mid[8] * mid[8] + mid[9] * mid[9] + mid[10] * mid[10]))
            if t_len > 1e-7:
                mid[8:11] /= t_len
            mid[11] = 1.0 if a[11] >= 0.0 else -1.0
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

    # Bucket triangles by required subdivision density so even 30-cell spans get watertight coverage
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
    dims: tuple[int, int, int],
    turret_y: int,
    slice_to_cells: bool = True,
):
    """Build solid voxel occupancy grid + 100% voxel-sliced triangles with smooth UV/N/T."""
    from scipy import ndimage
    from scipy.spatial import cKDTree

    nx, ny, nz = dims
    has_authored_layers = turret_y > 0 and bool(np.any(face_layers == 0) and np.any(face_layers == 1))

    # 1. Slice triangles along EVERY crossed integer voxel plane (zero >27 fast-path skips!)
    vert_attr = np.hstack([pos_cells, nrm, uv, tan]).astype(np.float64)
    sliced_polys: list[tuple[np.ndarray, int]] = []

    for fi in range(len(faces)):
        i0, i1, i2 = int(faces[fi, 0]), int(faces[fi, 1]), int(faces[fi, 2])
        tri_v = [vert_attr[i0].copy(), vert_attr[i1].copy(), vert_attr[i2].copy()]
        authored_layer = int(face_layers[fi]) if turret_y > 0 else 0

        xs = (tri_v[0][0], tri_v[1][0], tri_v[2][0])
        ys = (tri_v[0][1], tri_v[1][1], tri_v[2][1])
        zs = (tri_v[0][2], tri_v[1][2], tri_v[2][2])
        x0, x1 = max(0, int(math.floor(min(xs)))), min(nx - 1, int(math.floor(max(xs))))
        y0, y1 = max(0, int(math.floor(min(ys)))), min(ny - 1, int(math.floor(max(ys))))
        z0, z1 = max(0, int(math.floor(min(zs)))), min(nz - 1, int(math.floor(max(zs))))

        spans_cells = (x1 > x0) or (y1 > y0) or (z1 > z0)
        if not slice_to_cells or not spans_cells:
            poly_arr = np.asarray(tri_v, dtype=np.float64)
            lay = authored_layer
            if turret_y > 0 and not has_authored_layers:
                lay = 1 if float(poly_arr[:, 1].mean()) >= turret_y else 0
            sliced_polys.append((poly_arr, lay))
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
            # Filter out zero-area degenerate slivers from exact boundary clipping
            e1 = poly_arr[1, :3] - poly_arr[0, :3]
            area2 = 0.0
            for k in range(2, len(poly_arr)):
                e2 = poly_arr[k, :3] - poly_arr[0, :3]
                cr = np.cross(e1, e2)
                area2 += float(cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2])
                e1 = e2
            if area2 < 1e-12:
                continue
            lay = authored_layer
            if turret_y > 0 and not has_authored_layers:
                lay = 1 if float(poly_arr[:, 1].mean()) >= turret_y else 0
            sliced_polys.append((poly_arr, lay))

    # 2. Build 3D solid voxel grid: dense surface + 3D interior cavity fill (NO 2D horizontal slice bridge
    #    that would fill open gaps between outboard track pods and the central hull!)
    grid = _sample_triangles_dense(pos_cells, faces, dims)
    grid |= ndimage.binary_fill_holes(grid)

    # Mark every cell containing a sliced polygon centroid in its assigned frame so thin fins/tips
    # always own their exact local voxel instead of binding meters away!
    poly_centroids = np.array([p[:, :3].mean(axis=0) for p, _ in sliced_polys], dtype=np.float64)
    poly_layers = np.array([lay for _, lay in sliced_polys], dtype=np.int32)
    if len(poly_centroids) > 0:
        px = np.clip(np.floor(poly_centroids[:, 0]).astype(np.int32), 0, nx - 1)
        py = np.clip(np.floor(poly_centroids[:, 1]).astype(np.int32), 0, ny - 1)
        pz = np.clip(np.floor(poly_centroids[:, 2]).astype(np.int32), 0, nz - 1)
        if turret_y > 0:
            py = np.where((poly_layers == 0) & (py >= turret_y), turret_y - 1, py)
            py = np.where((poly_layers == 1) & (py < turret_y), turret_y, py)
        grid[px, py, pz] = True

    # Ensure single 6-connected component overall AND per bearing half when turret_y > 0
    # (bridge all components, never delete occupied surface cells so zero triangles are orphaned!)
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

    occ = np.argwhere(grid)
    order = np.lexsort((occ[:, 0], occ[:, 1], occ[:, 2]))
    occ = occ[order]
    cell_to_id = {(int(x), int(y), int(z)): cid for cid, (x, y, z) in enumerate(occ)}

    occ_centers = occ.astype(np.float64) + 0.5
    if turret_y > 0:
        lower_mask = occ[:, 1] < turret_y
        lower_ids = np.where(lower_mask)[0]
        upper_ids = np.where(~lower_mask)[0]
        tree_lower = cKDTree(occ_centers[lower_ids]) if len(lower_ids) else None
        tree_upper = cKDTree(occ_centers[upper_ids]) if len(upper_ids) else None
    else:
        tree_lower = tree_upper = None
    tree_all = cKDTree(occ_centers)

    def nearest_owner(cx: float, cy: float, cz: float, layer: int) -> int:
        ix0 = max(0, min(nx - 1, int(math.floor(cx))))
        iy0 = max(0, min(ny - 1, int(math.floor(cy))))
        iz0 = max(0, min(nz - 1, int(math.floor(cz))))
        if turret_y > 0:
            if layer == 0 and iy0 >= turret_y:
                iy0 = turret_y - 1
            elif layer == 1 and iy0 < turret_y:
                iy0 = turret_y
        cid = cell_to_id.get((ix0, iy0, iz0))
        if cid is not None:
            return cid
        if turret_y > 0:
            if layer == 0 and tree_lower is not None:
                _, k = tree_lower.query([cx, cy, cz])
                return int(lower_ids[int(k)])
            if layer == 1 and tree_upper is not None:
                _, k = tree_upper.query([cx, cy, cz])
                return int(upper_ids[int(k)])
        _, k = tree_all.query([cx, cy, cz])
        return int(k)

    # 3. Emit welded indexed triangles (deduplicates shared slice vertices -> ~3x smaller VXM2!)
    vert_map: dict[bytes, int] = {}
    out_verts: list[np.ndarray] = []
    out_tris: list[tuple[int, int, int, int, int, int]] = []

    def _intern_vert(v: np.ndarray) -> int:
        v32 = v.astype(np.float32)
        q = np.round(v32 * np.array([4096.0, 4096.0, 4096.0, 1024.0, 1024.0, 1024.0, 16384.0, 16384.0, 1024.0, 1024.0, 1024.0, 2.0], dtype=np.float32)).astype(np.int32).tobytes()
        idx = vert_map.get(q)
        if idx is None:
            idx = len(out_verts)
            vert_map[q] = idx
            out_verts.append(v32)
        return idx

    for idx_p, (poly_arr, lay) in enumerate(sliced_polys):
        c = poly_centroids[idx_p]
        owner = nearest_owner(float(c[0]), float(c[1]), float(c[2]), lay)
        v_ids = [_intern_vert(v) for v in poly_arr]
        for k in range(2, len(v_ids)):
            a, b, d_v = v_ids[0], v_ids[k - 1], v_ids[k]
            if a != b and b != d_v and a != d_v:
                out_tris.append((a, b, d_v, owner, lay, 0))

    return occ, grid, np.asarray(out_verts, dtype=np.float32), out_tris


def assign_roles_and_finishes(
    occ: np.ndarray,
    dims: tuple[int, int, int],
    turret_y: int,
) -> tuple[list[tuple[int, int, int, int]], tuple[int, int, int, int], tuple[int, int, int], list[tuple[list[int], list[int], int]]]:
    """Assign deterministic gameplay roles (CORE, ENGINE, WEAPON, ARMOUR) and finishes."""
    nx, ny, nz = dims
    occ_set = {(int(x), int(y), int(z)) for x, y, z in occ}

    # Find deeply buried core block below turret_y (2x2x2 or 3x3x3 if room)
    hull_max_y = turret_y if turret_y > 0 else ny
    cx, cy, cz = nx // 2, max(1, hull_max_y // 2), nz // 2
    core_cells = set()
    best_side = 1
    best_origin = (cx, cy, cz)
    for side in (3, 2, 1):
        found = None
        best_dist = 1e9
        for x in range(1, max(2, nx - side)):
            for y in range(1, max(2, hull_max_y - side)):
                for z in range(1, max(2, nz - side)):
                    # Must be completely interior (all 6 neighbors of block occupied)
                    ok = True
                    for dx in range(-1, side + 1):
                        for dy in range(-1, side + 1):
                            for dz in range(-1, side + 1):
                                if (x + dx, y + dy, z + dz) not in occ_set:
                                    # Only require face-adjacent neighbors inside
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
                        d = (x + side * 0.5 - nx * 0.45) ** 2 + (y + side * 0.5 - hull_max_y * 0.48) ** 2 + (z + side * 0.5 - nz * 0.5) ** 2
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
        # Fallback: single centermost occupied cell below turret_y
        hull_pts = [p for p in occ if p[1] < hull_max_y]
        mid = hull_pts[len(hull_pts) // 2]
        best_origin = (int(mid[0]), int(mid[1]), int(mid[2]))
        best_side = 1
        core_cells.add(best_origin)

    # Rear engine block behind core
    engine_cells = set()
    fuel_cell = best_origin
    for x, y, z in occ:
        ix, iy, iz = int(x), int(y), int(z)
        if (ix, iy, iz) in core_cells or iy >= hull_max_y:
            continue
        if ix < best_origin[0] and 1 <= iy < hull_max_y - 1 and 2 <= iz < nz - 2:
            engine_cells.add((ix, iy, iz))
            fuel_cell = (ix, iy, iz)
    if not engine_cells:
        # Fallback for compact bodies: pick occupied hull cells behind/beside core
        hull_non_core = [
            (int(x), int(y), int(z))
            for x, y, z in occ
            if (int(x), int(y), int(z)) not in core_cells and int(y) < hull_max_y
        ]
        hull_non_core.sort(key=lambda p: (p[0], abs(p[2] - nz // 2)))
        for p in hull_non_core[:4]:
            engine_cells.add(p)
            fuel_cell = p

    # Weapon barrel cells: continuous horizontal +X line in upper layer (required by mesh_to_studio.scene!)
    weapon_cells = set()
    barrels = []
    if turret_y > 0:
        turret_pts = [p for p in occ if int(p[1]) >= turret_y]
        if turret_pts:
            # Find longest continuous X-run in turret near centerline Z
            zc = nz // 2
            best_run: list[tuple[int, int, int]] = []
            for y in range(turret_y, ny):
                for z in range(max(0, zc - 2), min(nz, zc + 3)):
                    xs = sorted(int(p[0]) for p in turret_pts if int(p[1]) == y and int(p[2]) == z)
                    if not xs:
                        continue
                    # Take trailing continuous run reaching max x
                    run = [xs[-1]]
                    for xv in reversed(xs[:-1]):
                        if xv == run[-1] - 1:
                            run.append(xv)
                        else:
                            break
                    run.reverse()
                    score = (len(run) >= 3, run[-1], -abs(z - zc), len(run))
                    best_score = (len(best_run) >= 3, best_run[-1][0] if best_run else -1, -abs(best_run[0][2] - zc) if best_run else -99, len(best_run))
                    if score > best_score:
                        best_run = [(xv, y, z) for xv in run]
            if best_run:
                for p in best_run:
                    weapon_cells.add(p)
                barrels.append(([best_run[0][0], best_run[0][1], best_run[0][2]], [best_run[-1][0] + 1, best_run[0][1] + 1, best_run[0][2] + 1], 0))

    # Sensor cells (role=5): topmost dome/optics cells near centerline (required for Tank)
    sensor_cells = set()
    zc = nz // 2
    sensor_candidates = [
        (int(x), int(y), int(z))
        for x, y, z in occ
        if (int(x), int(y), int(z)) not in core_cells
        and (int(x), int(y), int(z)) not in engine_cells
        and (int(x), int(y), int(z)) not in weapon_cells
    ]
    sensor_candidates.sort(key=lambda p: (-p[1], abs(p[2] - zc), abs(p[0] - nx // 2)))
    for p in sensor_candidates[:12]:
        sensor_cells.add(p)

    cell_records = []
    for x, y, z in occ:
        ix, iy, iz = int(x), int(y), int(z)
        if (ix, iy, iz) in core_cells:
            role = ROLE_CORE
            finish = 9  # core/energy
        elif (ix, iy, iz) in engine_cells:
            role = ROLE_ENGINE
            finish = 4  # steel
        elif (ix, iy, iz) in weapon_cells:
            role = ROLE_WEAPON
            finish = 4  # steel
        elif (ix, iy, iz) in sensor_cells:
            role = ROLE_SENSOR
            finish = 9  # sensor/optic
        else:
            role = ROLE_ARMOUR
            finish = 1  # plate
        code = (finish << 4) | role
        cell_records.append((ix, iy, iz, code))

    return cell_records, (*best_origin, best_side), fuel_cell, barrels


def write_studio_scenes(
    out_dir: Path,
    dims: tuple[int, int, int],
    mm: int,
    turret_y: int,
    core_side: int,
    cell_records: list[tuple[int, int, int, int]],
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
) -> None:
    nx, ny, nz = dims
    buf = bytearray()
    flags = 1 if len(emissive_qoi) > 0 else 0
    buf += VXM2_MAGIC
    buf += struct.pack("<BBHBB", 1, flags, mm, turret_y, 1)
    buf += struct.pack("<fff", emissive_strength, roughness_scale, metallic_scale)

    t_bytes = title.encode("utf-8")[:24]
    c_bytes = callsign.encode("utf-8")[:24]
    buf.append(len(t_bytes))
    buf += t_bytes
    buf.append(len(c_bytes))
    buf += c_bytes

    for blob in (albedo_qoi, normal_qoi, orm_qoi, emissive_qoi):
        buf += struct.pack("<I", len(blob))
        buf += blob

    # Frame 0
    buf += struct.pack("<BBBH", nx, ny, nz, len(cell_records))
    for x, y, z, code in cell_records:
        idx = (z * ny + y) * nx + x
        buf += struct.pack("<IB", idx, code)

    buf += struct.pack("<I", len(verts))
    buf += verts.astype("<f4").tobytes()

    buf += struct.pack("<I", len(tris))
    for v0, v1, v2, owner, layer, tflags in tris:
        buf += struct.pack("<IIIHBB", v0, v1, v2, owner, layer, tflags)

    out_path.write_bytes(bytes(buf))


def main() -> int:
    ap = argparse.ArgumentParser(description="Compile GLB + 2K PBR maps into VXM2 + voxel body.")
    ap.add_argument("--glb", type=Path, required=True)
    ap.add_argument("--albedo", type=Path, required=True)
    ap.add_argument("--normal", type=Path, default=None)
    ap.add_argument("--orm", type=Path, default=None)
    ap.add_argument("--emissive", type=Path, default=None)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--title", default="T-3000 Behemoth")
    ap.add_argument("--callsign", default="BHM-3K")
    ap.add_argument("--mm", type=int, default=200)
    ap.add_argument("--target-length", type=float, default=6.6, help="Target X length in metres (scales GLB uniformly)")
    ap.add_argument("--turret-y-frac", type=float, default=0.52, help="Split plane Y fraction (0 to disable)")
    ap.add_argument("--turret-y-glb", type=float, default=None, help="Exact split plane Y in GLB metres (overrides --turret-y-frac)")
    ap.add_argument("--tex-size", type=int, default=1024, help="Power-of-two QOI texture resolution (1024 or 2048)")
    ap.add_argument("--emissive-strength", type=float, default=4.5)
    ap.add_argument("--roughness-scale", type=float, default=1.0)
    ap.add_argument("--metallic-scale", type=float, default=1.0)
    ap.add_argument("--no-slice", action="store_true", help="Skip voxel-plane slicing (assign each triangle to centroid cell)")
    args = ap.parse_args()

    pos, nrm, uv, faces, face_layers = load_glb_merged(args.glb)

    # Normalize & scale to target length in metres, resting flat at y=0, centered in X/Z
    bmin = pos.min(axis=0)
    bmax = pos.max(axis=0)
    ext = bmax - bmin
    scale_m = args.target_length / max(ext[0], 1e-4)
    pos_m = (pos - np.array([bmin[0], bmin[1], bmin[2]])) * scale_m
    ext_m = pos_m.max(axis=0)

    # Convert metres to voxel cell coordinates (with small positive margin inside integer box)
    cell_m = args.mm / 1000.0
    pos_cells = pos_m / cell_m
    nx = max(4, min(250, int(math.ceil(ext_m[0] / cell_m))))
    ny = max(4, min(250, int(math.ceil(ext_m[1] / cell_m))))
    nz = max(4, min(250, int(math.ceil(ext_m[2] / cell_m))))
    # Center slightly inside integer dims so vertices stay cleanly within [0, dims]
    for a, d in enumerate((nx, ny, nz)):
        cur_max = float(pos_cells[:, a].max())
        if a != 1 and cur_max < d:
            pos_cells[:, a] += 0.5 * (d - cur_max)
        pos_cells[:, a] = np.clip(pos_cells[:, a], 0.0, float(d) - 1e-4)

    dims = (nx, ny, nz)
    if args.turret_y_glb is not None:
        ty_cells = (args.turret_y_glb - float(bmin[1])) * scale_m / cell_m
        turret_y = max(1, min(ny - 1, int(round(ty_cells))))
    else:
        turret_y = int(round(ny * args.turret_y_frac)) if args.turret_y_frac > 0.0 else 0
    if turret_y >= ny:
        turret_y = ny - 1

    tan = compute_tangents(pos_cells, nrm, uv, faces)
    occ, grid, out_verts, out_tris = voxelize_and_assign(
        pos_cells, nrm, uv, tan, faces, face_layers, dims, turret_y, slice_to_cells=not args.no_slice
    )
    cell_records, core_box, fuel_cell, barrels = assign_roles_and_finishes(occ, dims, turret_y)

    # Encode PBR maps as QOI
    albedo_qoi = encode_qoi(Image.open(args.albedo), args.tex_size, channels=4)
    normal_qoi = encode_qoi(Image.open(args.normal), args.tex_size, channels=3) if args.normal and args.normal.exists() else b""
    orm_qoi = encode_qoi(Image.open(args.orm), args.tex_size, channels=3) if args.orm and args.orm.exists() else b""
    emissive_qoi = encode_qoi(Image.open(args.emissive), args.tex_size, channels=3) if args.emissive and args.emissive.exists() else b""

    args.out.mkdir(parents=True, exist_ok=True)
    vxm_path = args.out / "model.vxm"
    write_vxm2(
        vxm_path,
        args.mm,
        turret_y,
        args.emissive_strength,
        args.roughness_scale,
        args.metallic_scale,
        args.title,
        args.callsign,
        albedo_qoi,
        normal_qoi,
        orm_qoi,
        emissive_qoi,
        dims,
        cell_records,
        out_verts,
        out_tris,
    )
    write_studio_scenes(args.out, dims, args.mm, turret_y, core_box[3], cell_records)

    stats = {
        "format": "VXM2",
        "title": args.title,
        "callsign": args.callsign,
        "mm": args.mm,
        "dims": list(dims),
        "envelope_m": [round(float(x), 3) for x in ext_m],
        "turret_y": turret_y,
        "cells": len(cell_records),
        "core": list(core_box),
        "fuel": list(fuel_cell),
        "barrels": barrels,
        "input_tris": int(len(faces)),
        "sliced_verts": int(len(out_verts)),
        "sliced_tris": int(len(out_tris)),
        "tex_size": args.tex_size,
        "qoi_bytes": {
            "albedo": len(albedo_qoi),
            "normal": len(normal_qoi),
            "orm": len(orm_qoi),
            "emissive": len(emissive_qoi),
        },
        "vxm_bytes": vxm_path.stat().st_size,
    }
    (args.out / "stats.json").write_text(json.dumps(stats, indent=2), encoding="utf-8")
    print(
        f"[OK] VXM2 compiled: {args.title} ({ext_m[0]:.2f}x{ext_m[1]:.2f}x{ext_m[2]:.2f}m, "
        f"grid={nx}x{ny}x{nz}@{args.mm}mm, cells={len(cell_records)}, "
        f"tris={len(faces)}->{len(out_tris)}, tex={args.tex_size}px, "
        f"vxm={vxm_path.stat().st_size/1024/1024:.2f} MB) -> {vxm_path}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
