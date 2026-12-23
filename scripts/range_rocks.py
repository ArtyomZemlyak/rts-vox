"""Compile Poly Haven scans to WKM3 + three mipmapped material maps.

Run after range_sources.py with the same cache. Requires NumPy, SciPy, Pillow and meshoptimizer 0.2.30a0
for this optional bake, no Python dependencies at runtime. Local +Z points
out of the scarp. Each block is stored in a centred unit box.
"""
import json
from pathlib import Path
import struct
import argparse

import numpy as np
from PIL import Image

if __package__:
    from . import range_sources, world_files
else:
    import range_sources
    import world_files

DEST = Path(__file__).resolve().parents[1] / "data/asset-studio/world"
NAMES = ("mountainside", "namaqualand_cliff_02", "boulder_01", "namaqualand_boulder_05")


def read_mesh(home, name):
    """The pinned inputs have one untransformed, indexed Y-up glTF primitive."""
    doc = json.loads((home / (name + '_1k.gltf')).read_bytes())
    buf = (home / (name + '.bin')).read_bytes()

    def read(index):
        spec = doc["accessors"][index]
        view = doc["bufferViews"][spec["bufferView"]]
        n = {"VEC3": 3, "VEC2": 2, "SCALAR": 1}[spec["type"]]
        offset = spec.get("byteOffset", 0) + view.get("byteOffset", 0)
        dtype = {5126: "<f4", 5123: "<u2", 5125: "<u4"}[spec["componentType"]]
        assert "byteStride" not in view
        return np.frombuffer(buf, dtype=dtype, count=n*spec["count"], offset=offset).reshape(-1,n)

    prim = doc["meshes"][0]["primitives"][0]
    p, n, uv = (read(prim["attributes"][k]) for k in ("POSITION", "NORMAL", "TEXCOORD_0"))
    span = np.ptp(p, axis=0)
    return (p - p.min(0))/span - .5, n * span, uv, read(prim["indices"]).reshape(-1,3)


def weld_seams(mesh):
    """Collapse split normals on one smooth stone, never across UV charts."""
    p, normals, uv, faces = mesh
    _, first, remap = np.unique(np.column_stack((p, uv)), axis=0,
                                return_index=True, return_inverse=True)
    remap = remap.ravel()
    summed = np.zeros((len(first), 3))
    np.add.at(summed, remap, normals)
    if np.min(np.linalg.norm(summed, axis=1)) < 1.e-6:
        raise ValueError("Degenerate normal at a welded vertex")
    return p[first], unit(summed), uv[first], remap[faces]


def fit_face(mesh, name):
    """Align the scanned bedding plane with the slope in range_landscape.

    In local terrain coordinates +Z faces the viewer, Y+Z=0 is the support.
    Use the actual, often notched outline as the transition to bedrock.
    The original tangent UVs and hard normal splits survive reduction.
    """
    from scipy.ndimage import binary_dilation, binary_fill_holes, distance_transform_edt
    p, normals, uv, indices = mesh
    size, plane = {
        "mountainside": ((10.21, 10.52, 5.25), (.11, .13, .99)),
        "namaqualand_cliff_02": ((20.23, 7.18, 6.59), (-.05, .58, .81)),
    }[name]
    n = unit(np.array(plane))
    right = unit(np.cross([0., 1., 0.], n))
    to_plane = np.diag(size) @ np.stack((right, np.cross(n, right), n), axis=1)
    src = p @ to_plane
    extent = np.ptp(src, axis=0)
    to_plane = to_plane / (extent[0], extent[1], extent[1]*1.67)
    x, t, d = (p @ to_plane).T
    x -= .5*(x.min()+x.max())
    t -= .5*(t.min()+t.max())
    d -= np.median(d)
    # Determine distance to the true open boundary, including missing corners.
    # Filling holes prevents UV cuts from generating concentric artificial rims.
    footprint = np.zeros((218,218), dtype=bool)
    u, v = np.rint(200*np.stack((x,t))+108).astype(int)
    footprint[v,u] = True
    solid = binary_fill_holes(binary_dilation(footprint, iterations=4))
    dist = distance_transform_edt(solid)
    w = np.clip((dist[v,u]-6)/22, 0., 1.)
    blend = w*w*(3.-2*w)
    r = -.115 + blend*(.166 + d)
    pos = np.stack((x, t+r, r-t), axis=1)
    # Fade the displacement into the slope in the transformed frame. Chain
    # rule for the curved transition, then the Y/Z change of basis.
    local = normals @ np.linalg.inv(to_plane).T
    dx = np.gradient(dist,axis=1)[v,u]
    dt = np.gradient(dist,axis=0)[v,u]
    weight = local[:,2] / np.maximum(.22, blend)
    curve = weight*(.166+d)*6*w*(1-w)*(200/22)
    a = local[:,0]-dx*curve
    b = local[:,1]-dt*curve
    normal = np.stack((a,.5*(weight+b),.5*(weight-b)),axis=1)
    return pos, normal, uv, indices


def simplify(mesh, target, tolerance=.06):
    """Preserve UV seams, sharp edges and silhouette using meshoptimizer."""
    import ctypes
    import meshoptimizer

    positions, normals, uv, indices = mesh
    indices = np.ascontiguousarray(indices.ravel(), 'u4')
    normals = unit(normals)
    attrs = np.ascontiguousarray(np.hstack((normals, uv)), 'f')
    reduced = np.empty_like(indices)
    error = np.zeros(1, 'f')
    # meshoptimizer 0.2.30a0 passes this float through ctypes without argtypes.
    count = meshoptimizer.simplify_with_attributes(
        reduced, indices, np.ascontiguousarray(positions, 'f'), attrs,
        np.array([.04, .04, .04, .18, .18], 'f'),
        target_index_count=3*target, target_error=ctypes.c_float(tolerance),
        result_error=error,
    )
    if count < 3 or count % 3 or count > 3*target+6 or error[0] > tolerance+.0001:
        raise ValueError(f"Unable to simplify to {target} triangles, got {count//3}, error {error}")
    keep = reduced[:count]
    return positions[keep], normals[keep], uv[keep]


def pack_mesh(source, tile, target, name, tolerance=.06):
    xyz, normals, uv = simplify(source, target, tolerance)
    assert np.isfinite(normals).all() and len(xyz) < 100_000
    uv = (np.clip(uv, .002, .998) + [tile % 2, tile // 2]) * .5
    header = struct.pack("<H", len(name)) + name.encode("ascii")
    header += struct.pack("<ffBBI", 1., 0., 7, 0, len(xyz))
    vertices = np.empty((len(xyz), 9), "<f4")
    vertices[:,:8] = np.hstack((xyz, normals, uv))
    # Dark, iron-stained undersides in the scree. The terrain and moving
    # sunlight provide the remaining occlusion, including in the afternoon.
    shade = np.clip(.90 + xyz[:,1] * .34, .68, 1.)
    vertices.view("<u4")[:,8] = np.rint(shade*255).astype("u4") * 0x010101
    print(name, len(xyz)//3, "triangles")
    return header + vertices.tobytes()


def unit(vector):
    return vector / np.linalg.norm(vector, axis=-1, keepdims=True).clip(min=1.e-6)


def atlas(home, kind):
    buf = np.ones((2048,2048,4), dtype="f4")
    for i, name in enumerate(NAMES):
        with Image.open(home / f"{name}_{kind}_1k.png") as img:
            rgb = np.asarray(img.convert("RGB"), "f4")/255.
        if kind == "nor_gl":
            rgb = unit(rgb*2.-1.)
        if kind == "diff":
            # Use a common sediment palette while retaining iron and lichen.
            mean = np.array([.605,.566,.495]) if i < 2 else np.array([.53,.47,.40])
            rgb *= mean / np.median(rgb, axis=(0,1))
            weathered = rgb.mean(axis=2,keepdims=True) * [1.01, .943,.89]
            rgb = (.46*rgb+.54*weathered).clip(0,1)**2.2
        if kind == "arm":
            if name == "namaqualand_boulder_05":
                # In the pinned ARM, 23.7% of the triangle centres land
                # on black AO, including open, upward-facing facets.
                # Preserve roughness. Rebuild only this one channel.
                if __package__:
                    from . import scan_visibility
                else:
                    import scan_visibility
                with Image.open(home / f"{name}_nor_gl_1k.png") as img:
                    normal = unit(np.asarray(img.convert("RGB"), "f4") / 127.5 - 1.)
                rgb[:, :, 0] = scan_visibility.bake(read_mesh(home, name), normal[:, :, 2])
            rgb[:,:,1] = rgb[:,:,1].clip(.42,.99)
            rgb[:,:,2] = 0.
        x,z = (i%2)*1024, (i//2)*1024
        buf[z:z+1024,x:x+1024,:3] = rgb
    return mip_bytes(buf, kind)


def mip_bytes(buf, kind):
    """Filter a 2x source. Input RGB is linear light or signed tangent normals."""
    side = buf.shape[0]
    if buf.shape != (side, side, 4) or side < 2 or side & (side-1):
        raise ValueError("the PBR source must be a square power-of-two RGBA map")
    if kind not in ("diff", "arm", "nor_gl"):
        raise ValueError("unknown map type")
    out = bytearray()
    for level in range(side.bit_length()-2,-1,-1):
        dim = 1 << level
        buf = buf.reshape(dim,2,dim,2,4).mean(axis=(1,3))
        rgba = buf.copy()
        if kind == "nor_gl":
            rgba[:,:,:3] = unit(buf[:,:,:3])*.5+.5
        if kind == "diff":
            rgba[:,:,:3] **= 1./2.2
        out.extend(np.rint(rgba.clip(0,1)*255).astype("u1").tobytes())
    return bytes(out)


def products(home):
    range_sources.verify(home, NAMES)
    data = bytearray(b"WKM3")
    for i,name in enumerate(NAMES):
        mesh = read_mesh(home,name)
        if i < 2:
            mesh = fit_face(mesh, name)
        if name == "boulder_01":
            # The source has a hard normal split on most triangle edges.
            # Let the normal map recover the high-frequency variation.
            mesh = weld_seams(mesh)
        targets = ((4900, 1280), (4900, 1280), (2300, 640), (2300, 420))
        for lod, target in enumerate(targets[i]):
            data.extend(pack_mesh(mesh,i,target,f"outcrop_{i}_{lod}"))
        if name == "namaqualand_boulder_05":
            # Small fragments below the rim. Keep the two original LODs for
            # playable rocks and the larger boulders at a cliff's foot.
            data.extend(pack_mesh(mesh,i,128,"talus",tolerance=.142))
    yield DEST / "range-rocks.bin", data
    for kind in ("diff", "arm", "nor_gl"):
        yield DEST / f"range-rocks-{kind}.rgba", atlas(home,kind)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    world_files.finish(products(args.cache), verify=args.verify)
