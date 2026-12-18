"""One-file offline model browser. Bundle actual GLBs and engine-exported grids."""

import argparse
import base64
import hashlib
import json
import re
import struct
import zlib
from math import isfinite, prod
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FLEET = ROOT / "data/asset-studio/fleet"
VIEWS = ROOT / "scripts/fleet-gallery"
LABELS = {
    "Новые шасси": {
        "Meridian": "Меридиан",
        "Iris": "Ирис",
        "Fumarole": "Фумарола",
    },
    "Техника": {
        "Commander": "Командир",
        "Tank": "Танк",
        "EidolonTank": "Скат",
        "LightningTank": "Электротанк",
        "Strider": "Шагоход",
        "Spider": "Паук",
        "Walker04": "Тяжёлый шагоход",
        "Artillery": "Артиллерия",
        "ArtilleryT2": "Картечная артиллерия",
        "RazlomT3": "Разлом",
        "Crawler": "Краулер",
        "SkobaDrone": "Скоба",
        "PryahaT4": "Пряха",
        "KupelT4": "Купель",
    },
    "Сооружения": {
        "Base": "Командная база",
        "TurretT1": "Турель Т1",
        "TurretT2": "Энерготурель Т2",
        "ArtilleryTurretT2": "Артиллерийская башня",
        "ArtilleryTurretT3": "Осадная башня",
        "NuclearSilo": "Ядерная шахта",
        "GrebenStorage": "Склад «Гребень»",
        **{f"KilFactoryT{i}": f"Киль Т{i}" for i in range(1, 5)},
        **{f"PowerPlantT{i}": f"Электростанция Т{i}" for i in range(1, 4)},
    },
}


def packed(data):
    return base64.b64encode(zlib.compress(data, 6)).decode("ascii")


def links(kind, digest, header):
    """Offer one joint at a time, strictly from this GLB's measured contact graph."""
    report = ROOT / "docs/voxel-studio/metrics/parts.json"
    stats = json.loads(report.read_bytes())[kind.lower()]
    nodes = len(header["nodes"])
    joints = stats["joints"]
    choices = joints["single_breaks"]
    if (
        stats["source_sha256"] != digest
        or stats["nodes"] != nodes
        or stats["crossing_bearing"]
        or joints["missing"]
        or joints["incidental"]
        or {item["link"][1] for item in choices} != set(range(1, nodes + 1))
        or len(choices) != nodes
    ):
        raise ValueError(f"{kind}: check geometry and rebuild fleet_part_contacts.py report")
    return sorted(choices, key=lambda row: row["link"][1])


FOUNDRY_NODE_RE = re.compile(r"^F(\d{2,})_(.+)$")
NONZERO_MASK = bytes(int(i != 0) for i in range(256))


def _strict_int(value, label):
    if not isinstance(value, int) or isinstance(value, bool):
        raise ValueError(f"{label}: expected integer")
    return value


def _check_matrix(mat, label):
    if (
        not isinstance(mat, list)
        or len(mat) != 16
        or any(
            isinstance(v, bool) or not isinstance(v, (int, float)) or not isfinite(v)
            for v in mat
        )
    ):
        raise ValueError(f"{label}: expected 16 finite numbers")
    return [float(v) for v in mat]


def _matrices_close(a, b, tol):
    return all(abs(x - y) <= tol for x, y in zip(a, b))


def _expected_runtime_matrix(parts, fi):
    root_pitch = parts[0]["mm"] / 1000.0
    part = parts[fi]
    scale = part["mm"] / parts[0]["mm"]
    axes = [[v / scale for v in ax] for ax in part["axes"]]
    origin = [c * root_pitch for c in part["origin"]]
    return [
        axes[0][0], axes[0][1], axes[0][2], 0.0,
        axes[1][0], axes[1][1], axes[1][2], 0.0,
        axes[2][0], axes[2][1], axes[2][2], 0.0,
        origin[0], origin[1], origin[2], 1.0,
    ]


def _cell_xyz(cell, size, label, allow_index=True):
    sx, sy, sz = size
    if allow_index and isinstance(cell, int) and not isinstance(cell, bool):
        if not (0 <= cell < sx * sy * sz):
            raise ValueError(f"{label}: linear cell index out of bounds")
        return cell % sx, (cell // sx) % sy, cell // (sx * sy)
    if (
        isinstance(cell, list)
        and len(cell) == 3
        and all(isinstance(v, int) and not isinstance(v, bool) for v in cell)
    ):
        x, y, z = cell
        if not (0 <= x < sx and 0 <= y < sy and 0 <= z < sz):
            raise ValueError(f"{label}: cell coordinates out of bounds")
        return x, y, z
    raise ValueError(f"{label}: invalid cell coordinate")


def _decode_byte_layer(raw, label):
    if isinstance(raw, str):
        try:
            return bytes.fromhex(raw)
        except ValueError as err:
            raise ValueError(f"{label}: invalid hex string") from err
    if isinstance(raw, list) and all(
        isinstance(v, int) and not isinstance(v, bool) and 0 <= v <= 255 for v in raw
    ):
        return bytes(raw)
    raise ValueError(f"{label}: expected hex string or byte list")


def _read_grid_layers(grid, kind):
    registration = (grid / (kind + ".json")).read_bytes()
    parts = json.loads(registration)
    if not isinstance(parts, list) or not parts:
        raise ValueError(f"{kind}: invalid frame registration")
    paint = (grid / (kind + ".bin")).read_bytes()
    roles = (grid / (kind + ".roles")).read_bytes()
    n = sum(prod(p["size"]) for p in parts)
    occupied = n - roles.count(0)
    if (
        len(roles) != n
        or len(paint) != n
        or not occupied
        or roles.translate(NONZERO_MASK) != paint.translate(NONZERO_MASK)
        or max(roles) > 5
        or max(paint) > 15
    ):
        raise ValueError(f"{kind}: invalid exported layers")
    return registration, parts, paint, roles, occupied


def _parse_glb_header(glb, kind):
    if len(glb) < 28 or glb[:4] != b"glTF":
        raise ValueError(f"{kind}: invalid GLB header")
    version, total_len, chunk_len, chunk_type = struct.unpack_from("<4I", glb, 4)
    if version != 2 or total_len != len(glb) or chunk_type != 0x4E4F534A or 20 + chunk_len > len(glb):
        raise ValueError(f"{kind}: malformed GLB container")
    return json.loads(glb[20 : 20 + chunk_len])


def assembly_data(grid, kind, parts, roles, att_frames, expected_frames=None, body_members=None):
    members_path = grid / (kind + ".members")
    if not members_path.exists():
        raise ValueError(f"{kind}: missing {members_path.name}")
    members = members_path.read_bytes()
    if len(members) != len(roles):
        raise ValueError(f"{kind}: members byte length differs from roles")
    if not isinstance(att_frames, list) or len(att_frames) != len(parts):
        raise ValueError(f"{kind}: attachment frame count differs from registration")

    offsets = []
    sizes = []
    parents = []
    names_list = []
    counts_list = []
    mount_mins = []
    release_bases = []
    parsed_links = []
    raw_sockets = []
    offset = 0

    for fi, (part, af) in enumerate(zip(parts, att_frames)):
        if not isinstance(af, dict):
            raise ValueError(f"{kind}: frame {fi} attachment entry must be an object")
        if _strict_int(af.get("frame"), f"{kind}: frame {fi} index") != fi:
            raise ValueError(f"{kind}: frame {fi} index mismatch")
        if _strict_int(af.get("mm"), f"{kind}: frame {fi} mm") != part["mm"]:
            raise ValueError(f"{kind}: frame {fi} pitch differs from registration")
        parent = _strict_int(af.get("parent"), f"{kind}: frame {fi} parent")
        if not (0 <= parent < len(parts)) or (fi == 0 and parent != 0) or (fi > 0 and parent == fi):
            raise ValueError(f"{kind}: frame {fi} invalid parent {parent}")
        names = af.get("names")
        if (
            not isinstance(names, list)
            or not (1 <= len(names) <= 256)
            or any(not isinstance(nm, str) or not nm for nm in names)
            or len(set(names)) != len(names)
        ):
            raise ValueError(f"{kind}: frame {fi} invalid member names")
        if expected_frames is not None and names != expected_frames[fi]["names"]:
            raise ValueError(f"{kind}: frame {fi} attachment names differ from body.json")
        name_to_idx = {nm: idx for idx, nm in enumerate(names)}
        counts = af.get("counts")
        if not isinstance(counts, dict) or set(counts) != set(names):
            raise ValueError(f"{kind}: frame {fi} counts keys differ from names")
        expected_counts = []
        for nm in names:
            c = _strict_int(counts[nm], f"{kind}: frame {fi} count {nm}")
            if c <= 0:
                raise ValueError(f"{kind}: frame {fi} non-positive count for {nm}")
            expected_counts.append(c)
        release_base = af.get("release_base")
        if not isinstance(release_base, bool):
            raise ValueError(f"{kind}: frame {fi} release_base must be boolean")
        mount_min = _strict_int(af.get("mount_min"), f"{kind}: frame {fi} mount_min")
        if not (0 <= mount_min <= 65535):
            raise ValueError(f"{kind}: frame {fi} mount_min out of u16 range")

        sx, sy, sz = part["size"]
        if max(sx, sy, sz) > 65535:
            raise ValueError(f"{kind}: frame {fi} grid dimension exceeds u16")
        fn = sx * sy * sz
        f_roles = roles[offset : offset + fn]
        f_members = members[offset : offset + fn]
        if max(f_members, default=0) >= len(names):
            raise ValueError(f"{kind}: frame {fi} member index out of range")
        seen = [0] * len(names)
        for r, m in zip(f_roles, f_members):
            if r:
                seen[m] += 1
            elif m:
                raise ValueError(f"{kind}: frame {fi} air cell has non-zero member")
        if seen != expected_counts:
            raise ValueError(f"{kind}: frame {fi} member counts differ from grid")
        if body_members is not None and body_members[fi] is not None:
            b_mem = body_members[fi]
            shifted = bytes((m - 1) if r else 0 for r, m in zip(f_roles, b_mem))
            if b_mem != f_members and shifted != f_members:
                raise ValueError(f"{kind}: frame {fi} body.json members differ from .members")

        raw_links = af.get("links")
        if not isinstance(raw_links, list):
            raise ValueError(f"{kind}: frame {fi} links must be a list")
        frame_links = []
        for li, link in enumerate(raw_links):
            if not isinstance(link, dict):
                raise ValueError(f"{kind}: frame {fi} link {li} must be an object")
            a, b = link.get("a"), link.get("b")
            if a not in name_to_idx or b not in name_to_idx or a == b:
                raise ValueError(f"{kind}: frame {fi} link {li} invalid endpoints")
            ai, bi = name_to_idx[a], name_to_idx[b]
            hold = _strict_int(link.get("hold"), f"{kind}: frame {fi} link {li} hold")
            if not (0 <= hold <= 65535):
                raise ValueError(f"{kind}: frame {fi} link {li} hold out of u16 range")
            raw_pins = link.get("pins")
            if not isinstance(raw_pins, list):
                raise ValueError(f"{kind}: frame {fi} link {li} pins must be a list")
            pins = []
            for pi, pin in enumerate(raw_pins):
                if not isinstance(pin, list) or len(pin) != 2:
                    raise ValueError(f"{kind}: frame {fi} link {li} pin {pi} malformed")
                axis = _strict_int(pin[1], f"{kind}: frame {fi} link {li} pin {pi} axis")
                if axis not in (0, 1, 2):
                    raise ValueError(f"{kind}: frame {fi} link {li} pin {pi} invalid axis")
                x, y, z = _cell_xyz(pin[0], (sx, sy, sz), f"{kind}: frame {fi} link {li} pin {pi}")
                hx, hy, hz = x + (axis == 0), y + (axis == 1), z + (axis == 2)
                if not (hx < sx and hy < sy and hz < sz):
                    raise ValueError(f"{kind}: frame {fi} link {li} pin {pi} exits grid")
                lo_i = (z * sy + y) * sx + x
                hi_i = (hz * sy + hy) * sx + hx
                if not f_roles[lo_i] or not f_roles[hi_i]:
                    raise ValueError(f"{kind}: frame {fi} link {li} pin {pi} references air")
                if {f_members[lo_i], f_members[hi_i]} != {ai, bi}:
                    raise ValueError(f"{kind}: frame {fi} link {li} pin {pi} wrong owners")
                pins.append((x, y, z, axis))
            frame_links.append((ai, bi, hold, pins))

        offsets.append(offset)
        sizes.append((sx, sy, sz))
        parents.append(parent)
        names_list.append(names)
        counts_list.append(expected_counts)
        mount_mins.append(mount_min)
        release_bases.append(release_base)
        parsed_links.append(frame_links)
        raw_sockets.append(af.get("sockets"))
        offset += fn

    # Physical carriers may have higher indices than carried frames (e.g. 11 -> 27);
    # verify acyclicity without requiring monotonic parent numbering.
    for fi in range(len(parts)):
        cur = fi
        for _ in range(len(parts)):
            if cur == 0:
                break
            cur = parents[cur]
        else:
            raise ValueError(f"{kind}: cyclic parent frame hierarchy")

    bin_chunks = []
    packed_frames = []
    for fi in range(len(parts)):
        parent = parents[fi]
        sockets = raw_sockets[fi]
        if not isinstance(sockets, list):
            raise ValueError(f"{kind}: frame {fi} sockets must be a list")
        if not sockets and mount_mins[fi] != 0:
            raise ValueError(f"{kind}: frame {fi} mount_min must be 0 without sockets")
        if sockets and fi == parent:
            raise ValueError(f"{kind}: frame {fi} cannot socket to itself")
        psize = sizes[parent]
        poff = offsets[parent]
        csize = sizes[fi]
        coff = offsets[fi]
        parsed_sockets = []
        for si, pair in enumerate(sockets):
            if not isinstance(pair, list) or len(pair) != 2:
                raise ValueError(f"{kind}: frame {fi} socket {si} malformed")
            px, py, pz = _cell_xyz(
                pair[0], psize, f"{kind}: frame {fi} socket {si} parent", allow_index=False
            )
            qx, qy, qz = _cell_xyz(
                pair[1], csize, f"{kind}: frame {fi} socket {si} child", allow_index=False
            )
            pi = (pz * psize[1] + py) * psize[0] + px
            qi = (qz * csize[1] + qy) * csize[0] + qx
            if not roles[poff + pi] or not roles[coff + qi]:
                raise ValueError(f"{kind}: frame {fi} socket {si} references air")
            parsed_sockets.append((px, py, pz, qx, qy, qz))

        link_meta = []
        for ai, bi, hold, pins in parsed_links[fi]:
            for x, y, z, axis in pins:
                bin_chunks.append(struct.pack("<4H", x, y, z, axis))
            link_meta.append([ai, bi, hold, len(pins)])
        for px, py, pz, qx, qy, qz in parsed_sockets:
            bin_chunks.append(struct.pack("<6H", px, py, pz, qx, qy, qz))
        packed_frames.append({
            "p": parent,
            "n": names_list[fi],
            "c": counts_list[fi],
            "m": mount_mins[fi],
            "r": 1 if release_bases[fi] else 0,
            "l": link_meta,
            "s": len(parsed_sockets),
        })

    return {
        "frames": packed_frames,
        "members": packed(members),
        "pins": packed(b"".join(bin_chunks)),
    }


def foundry_model(grid, foundry, kind, name, category, attachments=None):
    _, parts, paint, roles, occupied = _read_grid_layers(grid, kind)
    model_dir = foundry / kind
    files = {}
    for fname in ("body.json", "model.glb", "model.vxm", "stats.json"):
        path = model_dir / fname
        if not path.is_file():
            raise ValueError(f"{kind}: missing foundry artifact {path}")
        files[fname] = path.read_bytes()

    stats = json.loads(files["stats.json"])
    body = json.loads(files["body.json"])
    if not isinstance(stats, dict) or not isinstance(body, dict):
        raise ValueError(f"{kind}: invalid foundry JSON metadata")
    if stats.get("kind") != kind or body.get("kind") != kind:
        raise ValueError(f"{kind}: foundry metadata kind mismatch")
    body_mm = _strict_int(body.get("mm"), f"{kind}: body.json mm")
    if body_mm <= 0 or _strict_int(stats.get("mm"), f"{kind}: stats.json mm") != body_mm:
        raise ValueError(f"{kind}: foundry pitch mismatch")

    stats_files = stats.get("files")
    if not isinstance(stats_files, dict):
        raise ValueError(f"{kind}: stats.json missing files manifest")
    for fname in ("model.glb", "body.json", "model.vxm"):
        rec = stats_files.get(fname)
        if not isinstance(rec, dict):
            raise ValueError(f"{kind}: stats.json missing record for {fname}")
        raw = files[fname]
        if _strict_int(rec.get("bytes"), f"{kind}: stats.json {fname} bytes") != len(raw):
            raise ValueError(f"{kind}: {fname} byte length differs from stats.json")
        if rec.get("sha256") != hashlib.sha256(raw).hexdigest():
            raise ValueError(f"{kind}: {fname} SHA-256 differs from stats.json")

    body_frames = body.get("frames")
    if not isinstance(body_frames, list) or len(body_frames) != len(parts):
        raise ValueError(f"{kind}: body.json frame count differs from exported grid")

    body_members_by_frame = []
    frame_names = []
    offset = 0
    for fi, (part, bf) in enumerate(zip(parts, body_frames)):
        if not isinstance(bf, dict):
            raise ValueError(f"{kind}: body.json frame {fi} must be an object")
        if bf.get("size") != part["size"]:
            raise ValueError(f"{kind}: body.json frame {fi} size differs from exported grid")
        if part["mm"] != body_mm:
            raise ValueError(f"{kind}: exported frame {fi} pitch differs from body.json")
        names = bf.get("names")
        if (
            not isinstance(names, list)
            or not (1 <= len(names) <= 256)
            or any(not isinstance(nm, str) or not nm for nm in names)
            or len(set(names)) != len(names)
        ):
            raise ValueError(f"{kind}: body.json frame {fi} invalid member names")
        frame_names.append(list(names))

        fn = prod(part["size"])
        f_roles = roles[offset : offset + fn]
        cell_bytes = _decode_byte_layer(bf.get("cells"), f"{kind}: body.json frame {fi} cells")
        if len(cell_bytes) != fn:
            raise ValueError(f"{kind}: body.json frame {fi} cells length mismatch")
        if cell_bytes.translate(NONZERO_MASK) != f_roles.translate(NONZERO_MASK):
            raise ValueError(f"{kind}: body.json frame {fi} occupancy differs from .roles")
        if "roles" in bf:
            b_roles = _decode_byte_layer(bf["roles"], f"{kind}: body.json frame {fi} roles")
            if b_roles != f_roles:
                raise ValueError(f"{kind}: body.json frame {fi} roles differ from .roles")
        else:
            lo_nib = bytes(b & 0x0F for b in cell_bytes)
            hi_nib = bytes(b >> 4 for b in cell_bytes)
            if lo_nib != f_roles and hi_nib != f_roles:
                raise ValueError(f"{kind}: body.json frame {fi} roles differ from .roles")

        b_mem = None
        if "members" in bf:
            b_mem = _decode_byte_layer(bf["members"], f"{kind}: body.json frame {fi} members")
            if len(b_mem) != fn:
                raise ValueError(f"{kind}: body.json frame {fi} members length mismatch")
            valid_zero = True
            valid_one = True
            for r, m in zip(f_roles, b_mem):
                if r == 0:
                    if m != 0:
                        raise ValueError(f"{kind}: body.json frame {fi} air cell has non-zero member")
                else:
                    if m >= len(names):
                        valid_zero = False
                    if not (1 <= m <= len(names)):
                        valid_one = False
            if not valid_zero and not valid_one:
                raise ValueError(f"{kind}: body.json frame {fi} member index out of range")
        body_members_by_frame.append(b_mem)
        offset += fn

    glb = files["model.glb"]
    header = _parse_glb_header(glb, kind)
    extras = header.get("asset", {}).get("extras", {})
    reg = extras.get("registration")
    if not isinstance(reg, dict):
        raise ValueError(f"{kind}: foundry GLB missing registration metadata")
    if reg.get("kind") != kind or _strict_int(reg.get("mm"), f"{kind}: GLB mm") != body_mm:
        raise ValueError(f"{kind}: foundry GLB registration metadata mismatch")
    if reg.get("sizes") != [bf["size"] for bf in body_frames]:
        raise ValueError(f"{kind}: foundry GLB sizes differ from body.json")
    reg_frames = reg.get("frames")
    if not isinstance(reg_frames, dict):
        raise ValueError(f"{kind}: foundry GLB registration missing frames map")

    scene_idx = header.get("scene", 0)
    scene_nodes = header["scenes"][scene_idx]["nodes"]
    expected_nodes = [
        (fi, nm, f"F{fi:02}_{nm}")
        for fi, names in enumerate(frame_names)
        for nm in names
    ]
    if len(scene_nodes) != len(expected_nodes):
        raise ValueError(f"{kind}: foundry GLB node count differs from member layout")

    frame_mats = {}
    for nid, (exp_fi, exp_nm, exp_node) in zip(scene_nodes, expected_nodes):
        node = header["nodes"][nid]
        node_name = node.get("name")
        if node_name != exp_node:
            raise ValueError(f"{kind}: foundry GLB node {node_name!r} does not match {exp_node!r}")
        match = FOUNDRY_NODE_RE.match(node_name)
        if not match or int(match.group(1)) != exp_fi or match.group(2) != exp_nm:
            raise ValueError(f"{kind}: invalid foundry GLB node name {node_name!r}")
        if node_name not in reg_frames:
            raise ValueError(f"{kind}: foundry GLB registration missing matrix for {node_name}")
        reg_mat = _check_matrix(reg_frames[node_name], f"{kind}: registration matrix {node_name}")
        node_mat = node.get("matrix")
        if node_mat is not None:
            checked_mat = _check_matrix(node_mat, f"{kind}: node matrix {node_name}")
            if not _matrices_close(checked_mat, reg_mat, 1e-4):
                raise ValueError(f"{kind}: node matrix differs from registration for {node_name}")
            mat = checked_mat
        else:
            mat = reg_mat
        if exp_fi in frame_mats:
            if not _matrices_close(frame_mats[exp_fi], mat, 1e-4):
                raise ValueError(f"{kind}: inconsistent matrices within frame {exp_fi}")
        else:
            exp_rt = _expected_runtime_matrix(parts, exp_fi)
            if not _matrices_close(mat, exp_rt, 5e-3):
                raise ValueError(f"{kind}: GLB matrix for {node_name} does not align runtime frame {exp_fi}")
            frame_mats[exp_fi] = mat

    row = {
        "name": name,
        "kind": kind,
        "category": category,
        "foundry": True,
        "registered": False,
        "joints": [],
        "occupied": occupied,
        "frames": parts,
        "frameNames": frame_names,
        "glb": packed(glb),
        "cells": packed(paint + roles),
    }
    if attachments is not None:
        row["assembly"] = assembly_data(
            grid,
            kind,
            parts,
            roles,
            attachments[kind],
            expected_frames=body_frames,
            body_members=body_members_by_frame,
        )
    return row


def model(grid, series, kind, name, category, attachments=None):
    registered = kind in series
    directory = FLEET / kind.lower()
    registration, parts, paint, roles, occupied = _read_grid_layers(grid, kind)
    if registered:
        source = FLEET / "registered" / (kind + ".glb")
        expected = series[kind]["glb_sha256"]
    else:
        source = directory / "model.glb"
        binding = json.loads((directory / "binding.json").read_bytes())
        expected = binding["source_sha256"]
        if occupied != binding["cells"] or parts[0]["size"] != binding["grid"]:
            raise ValueError(f"{kind}: wrong physical registration")
        check_studio_grid(directory, parts, roles, paint)
    glb = source.read_bytes()
    if hashlib.sha256(glb).hexdigest() != expected:
        raise ValueError(f"{kind}: model differs from its binding")
    header = _parse_glb_header(glb, kind)
    if registered:
        template = header["asset"]["extras"]["registration"]["template"]
        if template != hashlib.sha256(registration + paint).hexdigest():
            raise ValueError(f"{kind}: GLB and engine use different templates")
    row = {
        "name": name,
        "kind": kind,
        "category": category,
        "foundry": False,
        "registered": registered,
        "joints": [] if registered else links(kind, expected, header),
        "occupied": occupied,
        "frames": parts,
        "glb": packed(glb),
        "cells": packed(paint + roles),
    }
    if attachments is not None:
        row["assembly"] = assembly_data(grid, kind, parts, roles, attachments[kind])
    return row


def check_studio_grid(directory, frames, roles, paint):
    """Match every rest cell of a standalone model to its physical owner."""
    source = (directory / "body.ron").read_text(encoding="utf-8")
    raw = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"', source)[1])
    root = frames[0]
    nx, ny, nz = root["size"]
    seen = bytearray(len(raw))
    pos = 0
    for part in frames:
        if part["mm"] != root["mm"] or part["axes"] != [[1, 0, 0], [0, 1, 0], [0, 0, 1]]:
            raise ValueError("non-aligned rest frame in Studio preview")
        delta = [v - b for v, b in zip(part["origin"], root["origin"])]
        if any(v != round(v) for v in delta):
            raise ValueError("non-integral origin in Studio preview")
        dx, dy, dz = map(int, delta)
        sx, sy, sz = part["size"]
        for i in range(sx * sy * sz):
            if roles[pos + i]:
                x, y, z = i % sx + dx, i // sx % sy + dy, i // (sx * sy) + dz
                j = (z * ny + y) * nx + x
                if not (0 <= x < nx and 0 <= y < ny and 0 <= z < nz) or seen[j]:
                    raise ValueError("overlapping or escaped cell in Studio preview")
                seen[j] = roles[pos + i] | (paint[pos + i] << 4)
        pos += sx * sy * sz
    if seen != raw:
        raise ValueError(f"{directory.name}: preview cells differ from the shipped volume")


def build(grid, out, foundry=None, partial=False):
    ordered = [
        (group, kind, name)
        for group, items in LABELS.items()
        for kind, name in items.items()
    ]
    if partial:
        selected = [
            item
            for item in ordered
            if (grid / (item[1] + ".json")).is_file()
            and (foundry is None or (foundry / item[1] / "model.glb").is_file())
        ]
        if not selected:
            raise ValueError("no matching models found for --partial build")
    else:
        selected = ordered

    attachments_path = grid / "attachments.json"
    attachments = None
    if attachments_path.exists():
        attachments = json.loads(attachments_path.read_bytes())
        if not isinstance(attachments, dict):
            raise ValueError("attachments.json must be a JSON object")
        expected = {kind for _, kind, _ in selected}
        missing = expected - set(attachments)
        if missing:
            raise ValueError(f"attachments.json missing models: {sorted(missing)}")

    if foundry is not None:
        rows = [
            foundry_model(grid, foundry, kind, name, group, attachments=attachments)
            for group, kind, name in selected
        ]
        if not partial and len(rows) != 31:
            raise ValueError(f"expected 31 foundry models, got {len(rows)}")
    else:
        series = json.loads((FLEET / "series/report.json").read_bytes())
        rows = [
            model(grid, series, kind, name, group, attachments=attachments)
            for group, kind, name in selected
        ]
        if not partial and {r["kind"] for r in rows} != set(series).union(LABELS["Новые шасси"]):
            raise ValueError("missing model in the offline browser")

    data = json.dumps(rows, separators=(",", ":"), ensure_ascii=False).replace("<", "\\u003c")
    html = (VIEWS / "index.html").read_text(encoding="utf-8")
    for marker, text in [
        ("/*STYLES*/", (VIEWS / "style.css").read_text(encoding="utf-8")),
        ("/*ATTACHMENTS*/", (VIEWS / "attachments.js").read_text(encoding="utf-8")),
        ("/*VIEWER*/", (VIEWS / "viewer.js").read_text(encoding="utf-8")),
        ("/*DATA*/", data),
    ]:
        if html.count(marker) != 1:
            raise ValueError(f"template missing {marker}")
        html = html.replace(marker, text)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(html, encoding="utf-8", newline="\n")
    mode_tag = "foundry" if foundry is not None else "legacy"
    scope_tag = "partial" if partial else "full"
    print(f"{len(rows)} models ({mode_tag}, {scope_tag}), {out.stat().st_size} bytes, {out}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", type=Path, required=True, help="studio-volume --fleet directory")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--foundry",
        type=Path,
        default=None,
        help="compiled Foundry directory (data/asset-studio/foundry)",
    )
    parser.add_argument(
        "--partial",
        action="store_true",
        help="allow building a subset of kinds present in --grid",
    )
    args = parser.parse_args()
    build(args.grid, args.out, foundry=args.foundry, partial=args.partial)
