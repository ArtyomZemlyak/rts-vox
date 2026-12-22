"""Pre-join panel identities and independent Cycles visibility probes."""
from contextlib import contextmanager
import hashlib
import re
import numpy as np


def identity(name, frame, seed):
    key = f"{seed}/{frame}/{name}"
    digest = hashlib.sha256(key.encode()).digest()
    values = np.frombuffer(digest, dtype="<u4") / 2**32
    return dict(id=key, frame=frame, name=name, crop=values[:4].tolist(),
                ev=float(values[4] * .38 - .19), hue=float(values[5] * .04 - .02),
                rough=float(values[6] * .13 - .065), phase=float(values[7]))


def physical_id(name, lo, hi):
    """Keep the semantic stem and locate repeated parts to 0.1 mm, independent of join order."""
    stem = re.sub(r"\.\d{3,}$", "", name)
    bounds = np.rint(np.r_[lo, hi] * 10000).astype(int)
    return stem + "@" + ",".join(map(str, bounds))


def plan(objects, rotates, surface):
    rows = []
    for obj in objects:
        points = np.array([tuple(obj.matrix_world @ v.co) for v in obj.data.vertices])
        lo, hi = points.min(0), points.max(0)
        if not obj.get("part_id"):
            obj["part_id"] = physical_id(obj.name, lo, hi)
        row = identity(obj["part_id"], "turret" if rotates(obj) else "hull",
                       surface["finish"]["seed"])
        row.update(lo=lo.tolist(), hi=hi.tolist())
        rows.append(row)
    if len({r["id"] for r in rows}) != len(rows):
        raise ValueError("Duplicate physical panel identity")
    return rows


@contextmanager
def probes(materials, small):
    """Emit wide, socket and inside visibility. Restore the exact prior surface links."""
    saved, temporary = [], []
    try:
        for mat in materials:
            tree = mat.node_tree
            out = next(n for n in tree.nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output)
            socket = out.inputs["Surface"]
            saved.append((tree, socket.links[0].from_socket, socket))

            def add(kind):
                node = tree.nodes.new("ShaderNode"+kind)
                temporary.append((tree, node))
                return node

            em = add("Emission")
            rgb = add("CombineXYZ")
            for i, radius in enumerate((.28 if small else .40, .035, .035)):
                node = add("AmbientOcclusion")
                node.inputs["Distance"].default_value = radius
                node.samples = 8 if i == 2 else 16
                node.inside = node.only_local = i == 2
                tree.links.new(node.outputs["AO"], rgb.inputs[i])
            tree.links.new(rgb.outputs[0], em.inputs["Color"])
            tree.links.new(em.outputs[0], socket)
        yield
    finally:
        for tree, node in temporary:
            tree.nodes.remove(node)
        for tree, source, target in saved:
            tree.links.new(source, target)
