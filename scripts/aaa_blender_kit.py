"""Reusable AAA 3D Hard-Surface / Organic Modeling + Nano Banana PBR Baking Kit (Blender bpy).

Produces game-ready smooth/chamfered/subdivided meshes with pixel-registered 2K PBR maps
(albedo.png, normal.png, orm.png, emissive.png) ready for `scripts/vxm2_compile.py`.

Key invariants for the VXM2 material path:
- All Blender shader RGB sockets are SCENE-LINEAR: always convert sRGB swatches via `srgb_to_linear`.
- Never apply negative linear `ShaderNodeBrightContrast` (clamps R/G < 0 into dark navy blotches).
- Extract registered micro-height & seam-roughness directly from each Nano Banana albedo tile so
  100% of normal-map grooves, cavity AO, and roughness shifts align pixel-for-pixel with seams.
- Separate coated satin armor (`metallic ~ 0.22..0.55`) from bare machined metal (`metallic ~ 0.88`,
  high F0 `sRGB >= 0.45`) and matte vulcanized rubber (`metallic ~ 0.02`, `roughness ~ 0.88`).
- Emissive materials bake dark absorptive glass into `albedo.png` (so dead wrecks power off cleanly)
  and the authored swatches into `emissive.png`. Check hue and bloom at game exposure.

Run with:
    D:/rts-vox-tools/venv/Scripts/python.exe <builder_script.py>
"""
from __future__ import annotations

import math
from contextlib import contextmanager
import json
import struct
import tempfile
import time
import aaa_materials
import aaa_uv
from aaa_recipe import MAPS, fingerprint, sha
from dataclasses import asdict
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy.ndimage import gaussian_filter


def srgb_chan_to_linear(c: float) -> float:
    c = max(0.0, min(1.0, float(c)))
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def srgb_to_linear(rgb: tuple[float, float, float]) -> tuple[float, float, float]:
    return (srgb_chan_to_linear(rgb[0]), srgb_chan_to_linear(rgb[1]), srgb_chan_to_linear(rgb[2]))


def generate_clean_stealth_armor_tile(out_path: Path, size: int = 2048) -> Path:
    """Synthesize a supersampled (2x Lanczos) seamless military stealth metamaterial armor sheet.

    Unlike generic sci-fi floor-grating textures (which have black rectangular vent holes that turn
    into leopard spots under box projection), this sheet has uniform satin-brushed stealth plates,
    razor-thin 45/90-degree interlocking seam grooves, subtle +-1.8% plate tonal shifts, and flush
    corner pin-fasteners — zero random pixel static.
    """
    out_path.parent.mkdir(parents=True, exist_ok=True)
    hi = size * 2
    im = Image.new("L", (hi, hi), 140)
    dr = ImageDraw.Draw(im)

    def _p(u: float, v: float) -> tuple[float, float]:
        return (u * hi, v * hi)

    # Subtle 2x2 interlocking chamfered stealth plates (+-2.5 sRGB units out of 255 -> clean aerospace nuance)
    for ox in (0.0, 0.5):
        for oy in (0.0, 0.5):
            oct_pts = [
                _p(ox + 0.10, oy + 0.03),
                _p(ox + 0.40, oy + 0.03),
                _p(ox + 0.47, oy + 0.10),
                _p(ox + 0.47, oy + 0.40),
                _p(ox + 0.40, oy + 0.47),
                _p(ox + 0.10, oy + 0.47),
                _p(ox + 0.03, oy + 0.40),
                _p(ox + 0.03, oy + 0.10),
            ]
            tone = 143 if ((int(ox * 2) + int(oy * 2)) % 2 == 0) else 138
            dr.polygon(oct_pts, fill=tone)

            # Inner chamfered access hatch contour (same clean satin family, crisp thin seam)
            in_pts = [
                _p(ox + 0.16, oy + 0.12),
                _p(ox + 0.34, oy + 0.12),
                _p(ox + 0.38, oy + 0.16),
                _p(ox + 0.38, oy + 0.34),
                _p(ox + 0.34, oy + 0.38),
                _p(ox + 0.16, oy + 0.38),
                _p(ox + 0.12, oy + 0.34),
                _p(ox + 0.12, oy + 0.16),
            ]
            dr.polygon(in_pts, fill=141)

    seam_w = max(4, hi // 720)
    lip_w = seam_w + max(4, hi // 600)

    def _seam_poly(pts: list[tuple[float, float]]) -> None:
        closed = pts + [pts[0]]
        dr.line(closed, fill=149, width=lip_w, joint="curve")
        dr.line(closed, fill=76, width=seam_w, joint="curve")

    for ox in (0.0, 0.5):
        for oy in (0.0, 0.5):
            oct_pts = [
                _p(ox + 0.10, oy + 0.03),
                _p(ox + 0.40, oy + 0.03),
                _p(ox + 0.47, oy + 0.10),
                _p(ox + 0.47, oy + 0.40),
                _p(ox + 0.40, oy + 0.47),
                _p(ox + 0.10, oy + 0.47),
                _p(ox + 0.03, oy + 0.40),
                _p(ox + 0.03, oy + 0.10),
            ]
            _seam_poly(oct_pts)

            in_pts = [
                _p(ox + 0.16, oy + 0.12),
                _p(ox + 0.34, oy + 0.12),
                _p(ox + 0.38, oy + 0.16),
                _p(ox + 0.38, oy + 0.34),
                _p(ox + 0.34, oy + 0.38),
                _p(ox + 0.16, oy + 0.38),
                _p(ox + 0.12, oy + 0.34),
                _p(ox + 0.12, oy + 0.16),
            ]
            dr.line(in_pts + [in_pts[0]], fill=92, width=max(3, seam_w - 1), joint="curve")

            # Diagonal stealth tie-seams connecting octagon corners to tile borders seamlessly
            for ax, ay, bx, by in (
                (0.03, 0.10, 0.00, 0.10),
                (0.47, 0.10, 0.50, 0.10),
                (0.03, 0.40, 0.00, 0.40),
                (0.47, 0.40, 0.50, 0.40),
                (0.10, 0.03, 0.10, 0.00),
                (0.40, 0.03, 0.40, 0.00),
                (0.10, 0.47, 0.10, 0.50),
                (0.40, 0.47, 0.40, 0.50),
            ):
                dr.line([_p(ox + ax, oy + ay), _p(ox + bx, oy + by)], fill=82, width=seam_w)

            # Flush aerospace pin-fasteners in corners
            r_pin = max(3, hi // 640)
            for fx, fy in (
                (0.115, 0.052), (0.385, 0.052),
                (0.115, 0.448), (0.385, 0.448),
                (0.052, 0.115), (0.448, 0.115),
                (0.052, 0.385), (0.448, 0.385),
                (0.175, 0.142), (0.325, 0.142),
                (0.175, 0.358), (0.325, 0.358),
            ):
                px, py = _p(ox + fx, oy + fy)
                dr.ellipse((px - r_pin, py - r_pin, px + r_pin, py + r_pin), fill=84, outline=148, width=1)

    lo = im.resize((size, size), Image.Resampling.LANCZOS)
    arr = np.asarray(lo, dtype=np.float32)
    rgb = np.stack([arr * 0.96, arr * 0.99, np.clip(arr * 1.04, 0, 255)], axis=-1).astype(np.uint8)
    Image.fromarray(rgb, mode="RGB").save(out_path)
    return out_path


def paint_mask(size, polygons):
    mask = Image.new("L", size)
    draw = ImageDraw.Draw(mask)
    for polygon in polygons:
        draw.polygon([(x*size[0]/1024, y*size[1]/1024) for x,y in polygon], fill=255)
    return mask


def unpaint(lum, mask, substrate=None):
    """Replace paint BEFORE resampling or filtering, including across tile edges."""
    g = np.asarray(mask, np.float32)/255
    if g.shape != lum.shape:
        raise ValueError("Unregistered paint mask")
    if substrate is None:
        w = (g == 0).astype(np.float32)
        if not w.any():
            raise ValueError("Fully painted tile requires explicit substrate")
        # Normalized convolution excludes even antialiased paint from the estimate.
        sigma = max(2, min(lum.shape)/64)
        blur = lambda a: gaussian_filter(a, sigma, mode="wrap")
        support = blur(w)
        substrate = np.divide(blur(lum*w), support, where=support > 1e-6,
                              out=np.full_like(lum, lum[w > 0].mean()))
    if substrate.shape != lum.shape:
        raise ValueError("Unregistered substrate")
    return np.where(g > 0, substrate, lum)


def load_tile(path, space="Non-Color"):
    import bpy
    img = bpy.data.images.load(str(path.resolve()), check_existing=True)
    digest = sha(path)
    if img.get("source_sha") != digest:
        img.reload()
        img["source_sha"] = digest
    img.colorspace_settings.name = space
    return img


def prepare_registered_detail_maps(
    albedo_path: Path,
    cache_dir: Path,
    size: int = 2048,
    deadzone: float = 0.005,
    *, mask=None, substrate=None, record=None,
) -> tuple[Path, Path]:
    """Build pixel-registered 16-bit height & roughness maps from an albedo tile.

    Preserves crisp panel seams, bolts/rivets, and subtle rolled-metal plate variation
    in smooth 16-bit (`I;16`) precision so normal maps carry genuine readable relief
    (instead of flattening 87% of the surface) while avoiding 8-bit quantization static.
    """
    cache_dir.mkdir(parents=True, exist_ok=True)
    import hashlib
    def digest(image):
        return hashlib.sha256(image.convert("L").tobytes()).hexdigest() if image is not None else None
    params = dict(method="registered-v7", size=size, deadzone=deadzone,
                  source=sha(albedo_path), mask=digest(mask), substrate=digest(substrate))
    stem = f"{albedo_path.stem}_{size}_{fingerprint(params)[:20]}"
    out_h = cache_dir / f"{stem}_reg_height16.png"
    out_r = cache_dir / f"{stem}_reg_rough_delta.png"

    if record is not None:
        record.update(params, height=out_h.name, rough_delta=out_r.name)
    if out_h.exists() and out_r.exists():
        return out_h, out_r
    with Image.open(albedo_path) as source:
        im = source.convert("RGB")
    if mask is not None:
        base = None if substrate is None else np.asarray(substrate.convert("L"), np.float32)
        clean = unpaint(np.asarray(im.convert("L"), np.float32), mask, base)
        im = Image.fromarray(np.rint(clean).astype(np.uint8))
    im = im.resize((size, size), Image.Resampling.LANCZOS)
    lum = np.asarray(im.convert("L"), dtype=np.float32) / 255.0

    # Mild denoise to strip 1px JPEG ringing while preserving panel seams, bolts & brushed streaks
    lum_clean = gaussian_filter(lum, sigma=.45, mode="wrap")
    blur_mid = gaussian_filter(lum_clean, sigma=max(4.0, size / 180.0), mode="wrap")
    blur_broad = gaussian_filter(lum_clean, sigma=max(10.0, size / 44.0), mode="wrap")

    # 1. Deep panel grooves & recessed bolt sockets
    seam_dip = np.clip((blur_broad - lum_clean - deadzone) / 0.14, 0.0, 1.0)
    seam_smooth = seam_dip

    # 2. Raised panel chamfers, bolt rims & weld beads
    bevel_lip = np.clip((lum_clean - blur_broad - deadzone) / 0.12, 0.0, 0.45)
    lip_smooth = bevel_lip

    # 3. Subtle mid-frequency rolled-steel / brushed-titanium surface modulation (smooth C-inf!)
    micro_undul = np.clip((lum_clean - blur_mid) * 1.4, -0.08, 0.08)

    height = np.clip(0.76 - 0.68 * seam_smooth + 0.18 * lip_smooth + .4*micro_undul, 0.0, 1.0)
    # Crevices/seams are significantly rougher (grime/oxide), raised worn edges are sleeker
    rough_delta = np.clip(0.42 + 0.56 * seam_smooth - 0.22 * lip_smooth - micro_undul * 0.6, 0.0, 1.0)

    Image.fromarray(np.round(height * 65535.0).astype(np.uint16)).save(out_h)
    Image.fromarray(np.round(rough_delta * 255.0).astype(np.uint8)).save(out_r)
    return out_h, out_r


def reset_scene() -> None:
    import bpy

    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    prefs = bpy.context.preferences.addons.get("cycles")
    gpu_ok = False
    if prefs is not None:
        cp = prefs.preferences
        for dev_type in ("OPTIX", "CUDA"):
            try:
                cp.compute_device_type = dev_type
                cp.get_devices()
                gpus = [d for d in cp.devices if d.type == dev_type]
                if gpus:
                    for d in cp.devices:
                        d.use = d.type == dev_type
                    scene.cycles.device = "GPU"
                    gpu_ok = True
                    print(f"[aaa_blender_kit] Cycles GPU enabled: {dev_type} ({gpus[0].name})", flush=True)
                    break
            except Exception:
                continue
    if not gpu_ok:
        scene.cycles.device = "CPU"
        scene.render.threads_mode = "FIXED"
        scene.render.threads = 4
        print("[aaa_blender_kit] Cycles using CPU (4 threads)", flush=True)
    scene.cycles.samples = 24
    scene.cycles.use_denoising = False


def set_smooth_normals(obj, auto_angle_deg: float = 38.0) -> None:
    """Apply smooth shading with crisp hard-surface sharp edges by angle (Blender 5.x safe)."""
    import bmesh

    mesh = obj.data
    mesh.polygons.foreach_set("use_smooth", [True] * len(mesh.polygons))
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bm.edges.ensure_lookup_table()
    thresh = math.radians(auto_angle_deg)
    for e in bm.edges:
        if len(e.link_faces) == 2:
            ang = e.calc_face_angle(0.0)
            if ang > thresh:
                e.smooth = False
    bm.to_mesh(mesh)
    bm.free()
    mesh.update()


def add_bevel(obj, width: float = 0.025, segments: int = 1, angle_deg: float = 32.0) -> None:
    mod = obj.modifiers.new("Bevel", "BEVEL")
    mod.width = width
    mod.segments = segments
    mod.limit_method = "ANGLE"
    mod.angle_limit = math.radians(angle_deg)
    mod.miter_outer = "MITER_ARC" if hasattr(mod, "miter_outer") else mod.miter_outer
    mod.harden_normals = False


def add_subsurf(obj, levels: int = 2) -> None:
    mod = obj.modifiers.new("Subsurf", "SUBSURF")
    mod.levels = levels
    mod.render_levels = levels


def apply_all_modifiers(obj, strict: bool = True) -> None:
    import bpy

    bpy.context.view_layer.objects.active = obj
    obj.select_set(True)
    for mod in list(obj.modifiers):
        try:
            bpy.ops.object.modifier_apply(modifier=mod.name)
        except Exception as exc:
            if strict:
                obj.select_set(False)
                raise RuntimeError(f"Mandatory modifier {mod.name} ({mod.type}) failed on '{obj.name}': {exc}") from exc
            print(f"[warn] modifier {mod.name} on {obj.name}: {exc}")
    obj.select_set(False)


def boolean_cut(target, cutter, delete_cutter: bool = True, exact: bool = True) -> None:
    """Subtract `cutter` from `target` cleanly (transfers cutter material to cut interior faces!)."""
    import bpy

    apply_all_modifiers(target)
    apply_all_modifiers(cutter)
    # Ensure target carries cutter's material slot so recessed interior faces keep dark/glow material!
    existing = {m.name for m in target.data.materials if m is not None}
    for m in cutter.data.materials:
        if m is not None and m.name not in existing:
            target.data.materials.append(m)
            existing.add(m.name)

    mod = target.modifiers.new("BoolCut", "BOOLEAN")
    mod.operation = "DIFFERENCE"
    mod.object = cutter
    if hasattr(mod, "solver"):
        mod.solver = "EXACT" if exact else "FAST"
    if hasattr(mod, "material_mode"):
        mod.material_mode = "TRANSFER"
    apply_all_modifiers(target)
    if delete_cutter:
        bpy.data.objects.remove(cutter, do_unlink=True)


def create_mesh_object(name: str, bm, material=None, collection=None):
    import bpy
    import bmesh

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    mesh = bpy.data.meshes.new(name)
    bm.normal_update()
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    (collection or bpy.context.scene.collection).objects.link(obj)
    if material is not None:
        obj.data.materials.append(material)
    return obj


def make_box(
    name: str,
    lo: tuple[float, float, float],
    hi: tuple[float, float, float],
    mat=None,
    bevel: float = 0.022,
    segs: int = 1,
):
    import bmesh
    from mathutils import Matrix

    bm = bmesh.new()
    cx = 0.5 * (lo[0] + hi[0])
    cy = 0.5 * (lo[1] + hi[1])
    cz = 0.5 * (lo[2] + hi[2])
    sx = max(1e-4, abs(hi[0] - lo[0]))
    sy = max(1e-4, abs(hi[1] - lo[1]))
    sz = max(1e-4, abs(hi[2] - lo[2]))
    bmesh.ops.create_cube(
        bm,
        size=1.0,
        matrix=Matrix.Translation((cx, cy, cz)) @ Matrix.Diagonal((sx, sy, sz, 1.0)),
    )
    obj = create_mesh_object(name, bm, mat)
    if bevel > 0.0:
        add_bevel(obj, bevel, segs)
    return obj


def make_oriented_box(
    name: str,
    p0: tuple[float, float, float],
    p1: tuple[float, float, float],
    width: float,
    height: float,
    mat=None,
    bevel: float = 0.015,
    segs: int = 1,
    up_hint: tuple[float, float, float] = (0.0, 0.0, 1.0),
):
    """Create a chamfered rectangular beam/plate/strut between two 3D points `p0` -> `p1`."""
    import bmesh
    from mathutils import Matrix, Vector

    a = Vector(p0)
    b = Vector(p1)
    d = b - a
    length = d.length
    if length < 1e-5:
        return None
    x_ax = d.normalized()
    up = Vector(up_hint)
    if abs(x_ax.dot(up)) > 0.96:
        up = Vector((0.0, 1.0, 0.0))
    y_ax = up.cross(x_ax).normalized()
    z_ax = x_ax.cross(y_ax).normalized()

    rot = Matrix((x_ax, y_ax, z_ax)).transposed().to_4x4()
    mid = 0.5 * (a + b)
    xform = Matrix.Translation(mid) @ rot @ Matrix.Diagonal((length, max(1e-4, width), max(1e-4, height), 1.0))

    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0, matrix=xform)
    obj = create_mesh_object(name, bm, mat)
    if bevel > 0.0:
        add_bevel(obj, bevel, segs)
    return obj


def make_prism_z(
    name: str,
    pts_xy: list[tuple[float, float]],
    z0: float,
    z1: float,
    top_inset: float = 0.0,
    top_shift_xy: tuple[float, float] = (0.0, 0.0),
    mat=None,
    bevel: float = 0.02,
    segs: int = 1,
):
    """Extrude an arbitrary 2D polygon `(x, y)` from `z0` to `z1` with optional tapered/shifted top."""
    cx = sum(p[0] for p in pts_xy) / len(pts_xy)
    cy = sum(p[1] for p in pts_xy) / len(pts_xy)
    s = max(0.05, 1.0 - top_inset)
    ring0 = [(x, y, z0) for x, y in pts_xy]
    ring1 = [(cx + (x - cx) * s + top_shift_xy[0], cy + (y - cy) * s + top_shift_xy[1], z1) for x, y in pts_xy]
    return make_loft(name, [ring0, ring1], mat=mat, cap_ends=True, bevel=bevel, bevel_segs=segs)


def make_prism_y(
    name: str,
    pts_xz: list[tuple[float, float]],
    y0: float,
    y1: float,
    end_inset: float = 0.0,
    mat=None,
    bevel: float = 0.02,
    segs: int = 1,
):
    """Extrude a side-profile polygon `(x, z)` from `y0` to `y1` (ideal for track belts, blades, sponsons)."""
    cx = sum(p[0] for p in pts_xz) / len(pts_xz)
    cz = sum(p[1] for p in pts_xz) / len(pts_xz)
    s = max(0.05, 1.0 - end_inset)
    ym = 0.5 * (y0 + y1)
    if end_inset > 0.0:
        r_lo = [(cx + (x - cx) * s, y0, cz + (z - cz) * s) for x, z in pts_xz]
        r_mid0 = [(x, y0 + 0.12 * (y1 - y0), z) for x, z in pts_xz]
        r_mid1 = [(x, y1 - 0.12 * (y1 - y0), z) for x, z in pts_xz]
        r_hi = [(cx + (x - cx) * s, y1, cz + (z - cz) * s) for x, z in pts_xz]
        return make_loft(name, [r_lo, r_mid0, r_mid1, r_hi], mat=mat, cap_ends=True, bevel=bevel, bevel_segs=segs)
    ring0 = [(x, y0, z) for x, z in pts_xz]
    ring1 = [(x, y1, z) for x, z in pts_xz]
    return make_loft(name, [ring0, ring1], mat=mat, cap_ends=True, bevel=bevel, bevel_segs=segs)


def make_loft(
    name: str,
    rings: list[list[tuple[float, float, float]]],
    mat=None,
    cap_ends: bool = True,
    subsurf: int = 0,
    bevel: float = 0.0,
    bevel_segs: int = 1,
    poke_caps: bool = True,
    cyclic: bool = False,
):
    """Build a watertight lofted solid from ordered 3D rings with outward-guaranteed normals."""
    import bmesh

    bm = bmesh.new()
    ring_verts = [[bm.verts.new(p) for p in ring] for ring in rings]
    n_pts = len(rings[0])
    for r_i in range(len(ring_verts) if cyclic else len(ring_verts) - 1):
        a = ring_verts[r_i]
        b = ring_verts[(r_i + 1) % len(ring_verts)]
        for k in range(n_pts):
            k2 = (k + 1) % n_pts
            try:
                bm.faces.new((a[k], a[k2], b[k2], b[k]))
            except ValueError:
                pass
    if cap_ends and not cyclic and len(ring_verts) >= 2:
        from mathutils import Vector

        for cap_idx, end_rv in enumerate((list(reversed(ring_verts[0])), list(ring_verts[-1]))):
            try:
                n_cap = len(end_rv)
                use_quad_cap = False
                # Apply pure-quad Subsurf cap to the visible dorsal/top cap (cap_idx == 1)
                # while keeping the hidden bottom base cap footprint identical for voxel parity.
                if cap_idx == 1 and subsurf > 0 and poke_caps and n_cap >= 6 and n_cap % 2 == 0:
                    ctr = sum((v.co for v in end_rv), Vector((0.0, 0.0, 0.0))) / n_cap
                    radials = [v.co - ctr for v in end_rv]
                    area_vec = sum(
                        (radials[i].cross(radials[(i + 1) % n_cap]) for i in range(n_cap)),
                        Vector((0.0, 0.0, 0.0)),
                    )
                    if area_vec.length > 1e-8:
                        n_dir = area_vec.normalized()
                        use_quad_cap = all(
                            radials[i].cross(radials[(i + 1) % n_cap]).dot(n_dir) > 1e-7
                            for i in range(n_cap)
                        )
                if use_quad_cap:
                    # Pure-quad mirror-symmetric cap (max interior valence = 4) prevents
                    # Catmull-Clark Subsurf star-pole specular pinching on organic crests.
                    half_n = n_cap // 2
                    cx, cy, cz = ctr.x, ctr.y, ctr.z
                    inner = [
                        bm.verts.new((
                            cx + 0.58 * (v.co.x - cx),
                            cy + 0.58 * (v.co.y - cy),
                            cz + 0.58 * (v.co.z - cz),
                        ))
                        for v in end_rv
                    ]
                    for i in range(n_cap):
                        j = (i + 1) % n_cap
                        bm.faces.new((end_rv[i], end_rv[j], inner[j], inner[i]))
                    spine = [None] + [
                        bm.verts.new(0.5 * (inner[k].co + inner[n_cap - k].co))
                        for k in range(1, half_n)
                    ]
                    bm.faces.new((inner[0], inner[1], spine[1], inner[n_cap - 1]))
                    for k in range(1, half_n - 1):
                        bm.faces.new((inner[k], inner[k + 1], spine[k + 1], spine[k]))
                        bm.faces.new((spine[k], spine[k + 1], inner[n_cap - 1 - k], inner[n_cap - k]))
                    bm.faces.new((spine[half_n - 1], inner[half_n - 1], inner[half_n], inner[half_n + 1]))
                else:
                    f = bm.faces.new(end_rv)
                    if poke_caps and n_cap > 4:
                        bmesh.ops.poke(bm, faces=[f])
            except ValueError:
                pass
    obj = create_mesh_object(name, bm, mat)
    if bevel > 0.0:
        add_bevel(obj, bevel, bevel_segs)
    if subsurf > 0:
        add_subsurf(obj, subsurf)
        obj["smooth_angle"] = 48.0
    return obj


def armor_panel(name, project, outline, material, *, depth=.012, bevel=.003, socket=None):
    """Cap a backing plate. Gaps between independent caps expose its recessed floor."""
    if socket is not None:
        # A curved cap needs interior samples too. Sweep from a chamfered
        # through-hole to the edge, then back along the underside.
        rim = np.asarray(outline)
        hole = np.asarray(socket)
        if hole.shape != rim.shape:
            raise ValueError("Socket and outline need corresponding vertices")
        def row(t, h):
            return [project(x,y,h) for x,y in hole+t*(rim-hole)]
        steps = np.linspace(0,1,9)
        rings = [row(t,0.) for t in steps] + [row(t,-depth) for t in reversed(steps)]
        return make_loft(name, rings, material, cyclic=True, bevel=bevel, bevel_segs=2)
    rings = [[project(x, y, z) for x, y in outline] for z in (-depth, 0.)]
    return make_loft(name, rings, material, bevel=bevel, bevel_segs=2, poke_caps=False)


def socket_bolt(name, center, normal, head, washer, radius=.018):
    """Turned washer and a chamfered hex head with a blind hex socket, in metres."""
    n = np.asarray(normal, dtype=float)
    n /= np.linalg.norm(n)
    u = np.eye(3)[np.argmin(abs(n))]
    u = np.cross(n, u)
    u /= np.linalg.norm(u)
    v = np.cross(n, u)
    def turn(suffix, sides, profile, mat):
        angles = np.arange(sides)*math.tau/sides
        rim = np.outer(np.cos(angles), u)+np.outer(np.sin(angles), v)
        rings = [np.asarray(center)+radius*(r*rim+h*n) for h,r in profile]
        return make_loft(name+suffix, rings, mat)
    return (turn("_seat", 28, [(-.16,1.24),(.08,1.24),(.15,1.15)], washer),
            turn("_head", 6, [(.10,1.),(.43,1.),(.55,.88),(.55,.49),
                              (.47,.41),(.22,.41)], head))


def make_lathe(
    name: str,
    profile_xr: list[tuple[float, float]],
    axis_origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    axis: str = "X",
    segments: int = 24,
    mat=None,
    bevel: float = 0.0,
    cap_ends: bool = True,
):
    """Revolve a 2D (along_axis, radius) profile around X, Y, or Z to make barrels, wheels, collars."""
    rings = []
    ox, oy, oz = axis_origin
    for t, r in profile_xr:
        r_safe = max(0.002, r)
        ring = []
        for s in range(segments):
            ang = 2.0 * math.pi * s / segments
            ca, sa = math.cos(ang), math.sin(ang)
            if axis == "X":
                ring.append((ox + t, oy + r_safe * ca, oz + r_safe * sa))
            elif axis == "Y":
                ring.append((ox + r_safe * ca, oy + t, oz + r_safe * sa))
            else:
                ring.append((ox + r_safe * ca, oy + r_safe * sa, oz + t))
        rings.append(ring)
    obj = make_loft(name, rings, mat=mat, cap_ends=cap_ends, bevel=bevel)
    obj["smooth_angle"] = 48.0 if segments >= 12 else 22.0
    return obj


def make_cylinder_between(
    name: str,
    p0: tuple[float, float, float],
    p1: tuple[float, float, float],
    r0: float,
    r1: float | None = None,
    segments: int = 16,
    mat=None,
):
    """Create a smooth cylinder / tapered hydraulic piston between two 3D points."""
    from mathutils import Vector

    a = Vector(p0)
    b = Vector(p1)
    d = b - a
    if d.length < 1e-5:
        return None
    u = d.normalized()
    ref = Vector((0.0, 0.0, 1.0)) if abs(u.z) < 0.9 else Vector((0.0, 1.0, 0.0))
    v = u.cross(ref).normalized()
    w = u.cross(v).normalized()
    ra = max(0.002, r0)
    rb = max(0.002, r1 if r1 is not None else r0)
    rings = []
    for pos, rad in ((a, ra), (b, rb)):
        ring = []
        for s in range(segments):
            ang = 2.0 * math.pi * s / segments
            pt = pos + (v * math.cos(ang) + w * math.sin(ang)) * rad
            ring.append((pt.x, pt.y, pt.z))
        rings.append(ring)
    obj = make_loft(name, rings, mat=mat, cap_ends=True)
    obj["smooth_angle"] = 48.0 if segments >= 12 else 24.0
    return obj


def make_torus_ring(
    name: str,
    center: tuple[float, float, float],
    major_r: float,
    minor_r: float,
    axis: str = "X",
    major_seg: int = 28,
    minor_seg: int = 10,
    mat=None,
):
    """Create a closed accelerator ring/collar around X, Y, or Z axis."""
    import bmesh

    bm = bmesh.new()
    cx, cy, cz = center
    ring_verts = []
    for i in range(major_seg):
        theta = 2.0 * math.pi * i / major_seg
        ct, st = math.cos(theta), math.sin(theta)
        rv = []
        for j in range(minor_seg):
            phi = 2.0 * math.pi * j / minor_seg
            cp, sp = math.cos(phi), math.sin(phi)
            rr = major_r + minor_r * cp
            off = minor_r * sp
            if axis == "X":
                pt = (cx + off, cy + rr * ct, cz + rr * st)
            elif axis == "Y":
                pt = (cx + rr * ct, cy + off, cz + rr * st)
            else:
                pt = (cx + rr * ct, cy + rr * st, cz + off)
            rv.append(bm.verts.new(pt))
        ring_verts.append(rv)
    for i in range(major_seg):
        a = ring_verts[i]
        b = ring_verts[(i + 1) % major_seg]
        for j in range(minor_seg):
            j2 = (j + 1) % minor_seg
            bm.faces.new((a[j], b[j], b[j2], a[j2]))
    obj = create_mesh_object(name, bm, mat)
    obj["smooth_angle"] = 52.0
    return obj


def make_geodesic_shield_dome(
    name: str,
    center: tuple[float, float, float],
    rx: float,
    ry: float,
    rz: float,
    mat_lattice,
    mat_pane,
    subdivisions: int = 2,
    rib_thickness: float = 0.014,
    pane_recess: float = -0.008,
):
    """Build a watertight glowing Quantum Shield Dome with proud geodesic hex lattice & ZERO black cracks!

    Constructs:
    1. A smooth, gap-free hemispherical inner quantum energy dome (`mat_pane`, slot 1) with solid base cap.
    2. A crisp Goldberg hexagonal/pentagonal geodesic wireframe rib cage (`mat_lattice`, slot 0)
       riding cleanly proud (`+abs(pane_recess)`) over the smooth inner dome, eliminating inset black gaps!
    """
    import bmesh
    from mathutils import Vector

    cx, cy, cz = center
    lift = max(0.006, abs(pane_recess))

    # 1. Smooth, continuous inner quantum forcefield dome (zero holes, zero inset cracks!)
    bm = bmesh.new()
    bmesh.ops.create_icosphere(bm, subdivisions=max(3, subdivisions + 1), radius=1.0)
    # Clip cleanly at equator z = 0
    geom = list(bm.verts) + list(bm.edges) + list(bm.faces)
    bmesh.ops.bisect_plane(
        bm,
        geom=geom,
        plane_co=(0.0, 0.0, 0.0),
        plane_no=(0.0, 0.0, 1.0),
        clear_inner=True,
        clear_outer=False,
    )
    for v in bm.verts:
        v.co.x = cx + v.co.x * rx
        v.co.y = cy + v.co.y * ry
        v.co.z = cz + max(0.0, v.co.z) * rz
    boundary_edges = [e for e in bm.edges if len(e.link_faces) == 1]
    if boundary_edges:
        bmesh.ops.contextual_create(bm, geom=boundary_edges)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.material_index = 1  # mat_pane

    # 2. Proud Goldberg dual hexagonal/pentagonal geodesic glowing wireframe struts over the inner dome
    src = bmesh.new()
    bmesh.ops.create_icosphere(src, subdivisions=subdivisions, radius=1.0)
    src.verts.ensure_lookup_table()
    src.faces.ensure_lookup_table()

    # Collect unique dual edges connecting adjacent icosphere face centers above the equator
    face_pts = [f.calc_center_median().normalized() for f in src.faces]
    strut_pairs: list[tuple[Vector, Vector]] = []
    for e in src.edges:
        if len(e.link_faces) != 2:
            continue
        p0 = face_pts[e.link_faces[0].index]
        p1 = face_pts[e.link_faces[1].index]
        if p0.z < -0.02 and p1.z < -0.02:
            continue
        # Clamp edge endpoints cleanly onto equator z >= 0 on the unit hemisphere
        q0 = Vector((p0.x, p0.y, max(0.0, p0.z))).normalized()
        q1 = Vector((p1.x, p1.y, max(0.0, p1.z))).normalized()
        if (q1 - q0).length < 1e-4:
            continue
        w0 = Vector((cx + q0.x * (rx + lift), cy + q0.y * (ry + lift), cz + q0.z * (rz + lift)))
        w1 = Vector((cx + q1.x * (rx + lift), cy + q1.y * (ry + lift), cz + q1.z * (rz + lift)))
        strut_pairs.append((w0, w1))
    src.free()

    # Add crisp 6-sided glowing tubular struts for every geodesic rib into `bm` (material_index = 0)
    r_strut = max(0.005, rib_thickness * 0.65)
    n_seg = 6
    for w0, w1 in strut_pairs:
        d = w1 - w0
        if d.length < 1e-4:
            continue
        u = d.normalized()
        # Extend slightly at vertices so hex junctions fuse seamlessly with zero pinholes
        a = w0 - u * (r_strut * 0.85)
        b = w1 + u * (r_strut * 0.85)
        ref = Vector((0.0, 0.0, 1.0)) if abs(u.z) < 0.9 else Vector((0.0, 1.0, 0.0))
        vx = u.cross(ref).normalized()
        vy = u.cross(vx).normalized()
        r0 = []
        r1 = []
        for s in range(n_seg):
            ang = 2.0 * math.pi * s / n_seg
            off = (vx * math.cos(ang) + vy * math.sin(ang)) * r_strut
            r0.append(bm.verts.new(a + off))
            r1.append(bm.verts.new(b + off))
        for s in range(n_seg):
            s2 = (s + 1) % n_seg
            try:
                f = bm.faces.new((r0[s], r0[s2], r1[s2], r1[s]))
                f.material_index = 0
            except ValueError:
                pass

    obj = create_mesh_object(name, bm, mat_lattice)
    obj.data.materials.append(mat_pane)
    obj["smooth_angle"] = 52.0
    return obj


def make_pbr_material(
    name: str,
    albedo_path: Path | None = None,
    reg_cache_dir: Path | None = None,
    base_srgb: tuple[float, float, float] = (0.32, 0.36, 0.41),
    metallic: float = 0.30,
    roughness: float = 0.42,
    tex_scale: float = 0.45,
    albedo_contrast: float = 0.65,
    texture_blend: float = 0.68,
    edge_wear: float = 0.14,
    edge_srgb: tuple[float, float, float] = (0.68, 0.72, 0.76),
    cavity_darken: float = 0.36,
    grime_srgb: tuple[float, float, float] | None = None,
    bump_strength: float = 0.48,
    bump_distance: float = 0.012,
    emissive_srgb: tuple[float, float, float] | None = None,
    emissive_strength: float = 0.0,
    *, finish=None,
):
    """Create a physically calibrated Blender PBR shader with exact sRGB->Linear math,
    readable Nano Banana micro-detail, distinct metallic/roughness material contrast,
    and 16-bit smooth normal relief.
    """
    import bpy

    mat = bpy.data.materials.new(name)
    metallic, roughness = aaa_materials.substrate(name, metallic, roughness)
    record = dict(pigment_srgb=base_srgb, metallic=metallic, roughness=roughness,
                  edge_wear=edge_wear, edge_srgb=edge_srgb, grime_srgb=grime_srgb,
                  blend=texture_blend, contrast=albedo_contrast, cavity=cavity_darken,
                  bump_strength=bump_strength, bump_distance_m=bump_distance,
                  tile=albedo_path.name if albedo_path else None, repeat_m=1/tex_scale,
                  emission_srgb=emissive_srgb, emission_strength=emissive_strength,
                  finish=asdict(finish) if finish else None)
    mat["recipe"] = json.dumps(record)
    if bpy.app.version < (5, 0, 0):
        mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])

    # Pure Quantum Emissive shader: dark absorptive glass base color (powers off cleanly when dead)
    # + saturated sRGB emission (preserves vivid electric blue-cyan Bloom under AgX!)
    if emissive_srgb is not None and emissive_strength > 0.0:
        mat["is_emissive"] = True
        dark_glass_lin = srgb_to_linear((0.03, 0.06, 0.10))
        em_lin = srgb_to_linear(emissive_srgb)
        scale = min(1.0, emissive_strength)
        baked_em = (em_lin[0] * scale, em_lin[1] * scale, em_lin[2] * scale)
        # Store the constant colour for sub-pixel emitters (shield lattice, vents).
        mat["em_rgb"] = [round(255 * (12.92 * c if c <= .0031308 else 1.055 * c ** (1 / 2.4) - .055)) for c in baked_em]
        bsdf.inputs["Base Color"].default_value = (*dark_glass_lin, 1.0)
        bsdf.inputs["Roughness"].default_value = 0.12
        bsdf.inputs["Metallic"].default_value = 0.05
        if "Emission Color" in bsdf.inputs:
            bsdf.inputs["Emission Color"].default_value = (*baked_em, 1.0)
            bsdf.inputs["Emission Strength"].default_value = 1.0
        else:
            bsdf.inputs["Emission"].default_value = (*baked_em, 1.0)
        return mat

    base_lin = srgb_to_linear(base_srgb)
    edge_lin = srgb_to_linear(edge_srgb)
    pigment = nt.nodes.new("ShaderNodeRGB")
    pigment.name = "PanelPigment"
    pigment.outputs[0].default_value = (*base_lin, 1.)

    tex_coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (tex_scale, tex_scale, tex_scale)
    nt.links.new(tex_coord.outputs["Object"], mapping.inputs["Vector"])

    reg_h_path = None
    reg_r_path = None
    if albedo_path is not None and albedo_path.exists():
        c_dir = reg_cache_dir or (albedo_path.parent / "_reg_cache")
        mask = None
        if finish and finish.paint:
            with Image.open(albedo_path) as source:
                mask = paint_mask(source.size, finish.paint)
        reg_h_path, reg_r_path = prepare_registered_detail_maps(
            albedo_path, c_dir, mask=mask, record=record.setdefault("detail", {}))

        img = load_tile(albedo_path, "sRGB")
        tex_img = nt.nodes.new("ShaderNodeTexImage")
        tex_img.image = img
        tex_img.projection = "BOX"
        tex_img.projection_blend = .015
        nt.links.new(mapping.outputs["Vector"], tex_img.inputs["Vector"])

        # 16-bit registered height map preserving seams, bolts & rolled-metal variation
        h_img = load_tile(reg_h_path)
        h_img.colorspace_settings.name = "Non-Color"
        h_tex = nt.nodes.new("ShaderNodeTexImage")
        h_tex.image = h_img
        h_tex.projection = "BOX"
        h_tex.projection_blend = .015
        h_tex.interpolation = "Linear"
        nt.links.new(mapping.outputs["Vector"], h_tex.inputs["Vector"])

        # Detail multiplier: dark grooves dip to (1 - cavity_darken), raised edges pop cleanly
        det_range = nt.nodes.new("ShaderNodeMapRange")
        det_range.inputs["From Min"].default_value = 0.12
        det_range.inputs["From Max"].default_value = 0.88
        det_range.inputs["To Min"].default_value = max(0.24, 1.0 - cavity_darken)
        det_range.inputs["To Max"].default_value = 1.0 + 0.18 * albedo_contrast
        nt.links.new(h_tex.outputs["Color"], det_range.inputs["Value"])

        # Preserve authored Nano Banana texture character (panels, scratches, grime, tonal shifts)
        # by tint-multiplying normalized texture against `base_lin` rather than drowning it in flat color!
        tex_gain = nt.nodes.new("ShaderNodeMix")
        tex_gain.data_type = "RGBA"
        tex_gain.blend_type = "MULTIPLY"
        tex_gain.inputs["Factor"].default_value = 1.0
        # Lift base_lin proportionally to counteract texture mean (~0.45 sRGB -> ~0.17 lin) via gentle overlay mix
        nt.links.new(tex_img.outputs["Color"], tex_gain.inputs["A"])
        tint_scale = (
            min(2.6, base_lin[0] * 3.8 + 0.12),
            min(2.6, base_lin[1] * 3.8 + 0.12),
            min(2.6, base_lin[2] * 3.8 + 0.12),
            1.0,
        )
        tex_gain.inputs["B"].default_value = tint_scale

        hue_mix = nt.nodes.new("ShaderNodeMix")
        hue_mix.data_type = "RGBA"
        hue_mix.blend_type = "MIX"
        # `texture_blend` controls how much authored texture contrast comes through (default 0.68 -> rich!)
        hue_mix.inputs["Factor"].default_value = max(0.05, min(0.95, 1.0 - texture_blend))
        nt.links.new(pigment.outputs[0], hue_mix.inputs["B"])
        nt.links.new(tex_gain.outputs["Result"], hue_mix.inputs["A"])

        cav_mul = nt.nodes.new("ShaderNodeMix")
        cav_mul.name = "PanelDetail"
        cav_mul.data_type = "RGBA"
        cav_mul.blend_type = "MULTIPLY"
        cav_mul.inputs["Factor"].default_value = 1.0
        nt.links.new(hue_mix.outputs["Result"], cav_mul.inputs["A"])
        nt.links.new(det_range.outputs["Result"], cav_mul.inputs["B"])
        pre_ao_color = cav_mul.outputs["Result"]
        height_sock = h_tex.outputs["Color"]
    else:
        pre_ao_color = pigment.outputs[0]
        height_sock = None

    # Registered Roughness variation with genuine specular contrast (worn edges sleek, crevices matte grime)
    if reg_r_path is not None and reg_r_path.exists():
        r_img = load_tile(reg_r_path)
        r_img.colorspace_settings.name = "Non-Color"
        r_tex = nt.nodes.new("ShaderNodeTexImage")
        r_tex.image = r_img
        r_tex.projection = "BOX"
        r_tex.projection_blend = .015
        nt.links.new(mapping.outputs["Vector"], r_tex.inputs["Vector"])

        r_map = nt.nodes.new("ShaderNodeMapRange")
        r_map.name = "PanelRange"
        r_map.inputs["From Min"].default_value = 0.0
        r_map.inputs["From Max"].default_value = 1.0
        r_map.inputs["To Min"].default_value = max(0.08, roughness - .075)
        r_map.inputs["To Max"].default_value = min(0.96, roughness + .105)
        nt.links.new(r_tex.outputs["Color"], r_map.inputs["Value"])
        nt.links.new(r_map.outputs["Result"], bsdf.inputs["Roughness"])
    else:
        bsdf.inputs["Roughness"].default_value = roughness

    fields = None
    if finish:
        mat["v6"] = True
        if finish.grain or finish.rolled or finish.scratches:
            params = dict(method="periodic-linear-v6", seed=finish.seed, size=512)
            cache = reg_cache_dir or (albedo_path.parent / "_reg_cache" if albedo_path else None)
            if cache is None:
                raise ValueError("A procedural finish without a tile needs reg_cache_dir")
            path = cache / ("finish_" + fingerprint(params)[:20] + ".png")
            cache.mkdir(parents=True, exist_ok=True)
            if not path.exists():
                Image.fromarray(aaa_materials.finish_tile(finish)).save(path)
            record["micro"] = dict(params, file=path.name, sha=sha(path), space="Non-Color")
            sample = nt.nodes.new("ShaderNodeTexImage")
            sample.image = load_tile(path)
            sample.projection = "BOX"
            sample.projection_blend = .015
            coords = nt.nodes.new("ShaderNodeVectorMath")
            coords.operation = "MULTIPLY_ADD"
            nt.links.new(tex_coord.outputs["Object"], coords.inputs[0])
            coords.inputs[1].default_value = (1/finish.repeat_m,)*3
            phase = nt.nodes.new("ShaderNodeAttribute")
            phase.attribute_name = "finish_phase"
            nt.links.new(phase.outputs["Vector"], coords.inputs[2])
            nt.links.new(coords.outputs[0], sample.inputs[0])
            channels = nt.nodes.new("ShaderNodeSeparateXYZ")
            nt.links.new(sample.outputs[0], channels.inputs[0])
            fields = tuple(channels.outputs)
    mat["recipe"] = json.dumps(record)
    height_sock = aaa_materials.weather(nt, bsdf, pre_ao_color, edge_lin,
                          srgb_to_linear(grime_srgb or (.19, .145, .11)),
                          edge_wear, metallic, team="team" in name.lower(), finish=finish,
                          fields=fields, height=height_sock, local=tex_coord.outputs["Object"])

    # 16-bit Smooth Micro-Seam Bump (crisp readable panel grooves & bolts, zero 8-bit static)
    if height_sock is not None and bump_strength > 0.01:
        bump = nt.nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = min(0.85, bump_strength)
        bump.inputs["Distance"].default_value = bump_distance
        nt.links.new(height_sock, bump.inputs["Height"])
        nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])

    return mat


@contextmanager
def bake_state(materials):
    """Restore active targets and settings on every exit, including a failed bake."""
    import bpy
    ctx = bpy.context
    scene, active, selected = ctx.scene, ctx.view_layer.objects.active, list(ctx.selected_objects)
    mode = active.mode if active else None
    settings = [(obj, k, getattr(obj, k)) for obj, keys in (
        (scene.cycles, ("samples",)), (scene.render, ("threads_mode", "threads")),
        (scene.render.bake, ("margin", "use_clear", "normal_space", "normal_r", "normal_g", "normal_b",
                             "use_selected_to_active", "use_cage", "cage_object", "max_ray_distance", "cage_extrusion")),
    ) for k in keys]
    targets = []
    try:
        if active and mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        for mat in materials:
            tree = mat.node_tree
            previous = tree.nodes.active
            selection = [n for n in tree.nodes if n.select]
            node = tree.nodes.new("ShaderNodeTexImage")
            targets.append((tree, node, previous, selection))

        def activate(image):
            for tree, node, _, _ in targets:
                node.image = image
                for n in tree.nodes:
                    n.select = n == node
                tree.nodes.active = node

        yield activate
    finally:
        for tree, node, previous, selection in targets:
            tree.nodes.remove(node)
            for n in tree.nodes:
                n.select = n in selection
            tree.nodes.active = previous
        for obj, k, v in settings:
            setattr(obj, k, v)
        bpy.ops.object.select_all(action="DESELECT")
        for obj in selected:
            obj.select_set(True)
        ctx.view_layer.objects.active = active
        if active and mode != "OBJECT":
            bpy.ops.object.mode_set(mode=mode)


def bake_bevel_normals(high, low, target, ray_distance, *, cage=None, clearance=None):
    """Project one isolated high mesh onto its final, triangulated low UVs."""
    import bpy
    if high == low or ray_distance <= 0 or (clearance is not None and ray_distance >= clearance):
        raise ValueError("Invalid projection distance or pair")
    if not low.data.uv_layers.active or any(len(f.vertices) != 3 for f in low.data.polygons):
        raise ValueError("Triangulate and unwrap low before projection")
    if cage and ([tuple(p.vertices) for p in cage.data.polygons] !=
                 [tuple(p.vertices) for p in low.data.polygons]):
        raise ValueError("Cage topology mismatch")
    with bake_state(set(low.data.materials)) as activate:
        bpy.ops.object.select_all(action="DESELECT")
        high.select_set(True)
        low.select_set(True)
        bpy.context.view_layer.objects.active = low
        target.colorspace_settings.name = "Non-Color"
        activate(target)
        settings = bpy.context.scene.render.bake
        settings.normal_r, settings.normal_g, settings.normal_b = "POS_X", "POS_Y", "POS_Z"
        settings.cage_object = cage
        settings.cage_extrusion = 0. if cage else ray_distance*.5
        result = bpy.ops.object.bake(type="NORMAL", normal_space="TANGENT", use_selected_to_active=True,
                                     max_ray_distance=ray_distance, use_cage=bool(cage))
        if "FINISHED" not in result:
            raise RuntimeError("Normal projection cancelled")


def correct_export_tangents(path):
    """Repair nonorthogonal Mikk fallbacks on tiny UVs, retaining authored signs."""
    from aaa_audit import glb_chunks
    doc, binary = glb_chunks(path)
    buf = bytearray(binary)

    def vectors(index, width):
        acc = doc["accessors"][index]
        view = doc["bufferViews"][acc["bufferView"]]
        if acc["componentType"] != 5126:
            raise ValueError("Expected float Blender export")
        return np.ndarray((acc["count"],width), dtype="<f4", buffer=buf,
                          offset=view.get("byteOffset",0)+acc.get("byteOffset",0),
                          strides=(view.get("byteStride",4*width),4))

    corrected = 0
    for mesh in doc["meshes"]:
        for primitive in mesh["primitives"]:
            attrs = primitive["attributes"]
            normal = vectors(attrs["NORMAL"],3).astype(float)
            tangent = vectors(attrs["TANGENT"],4)
            dot = (normal*tangent[:,:3]).sum(1)
            bad = (np.abs(dot) > 1e-5) | (np.abs(np.linalg.norm(tangent[:,:3],axis=1)-1) > .001)
            if not bad.any():
                continue
            n = normal[bad]
            t = tangent[bad,:3]-dot[bad,None]*n
            collapsed = np.linalg.norm(t,axis=1) < 1e-6
            minor = np.eye(3)[np.argmin(np.abs(n[collapsed]),axis=1)]
            t[collapsed] = np.cross(n[collapsed], minor)
            tangent[bad,:3] = t/np.linalg.norm(t,axis=1,keepdims=True)
            corrected += int(bad.sum())
    if corrected:
        with path.open("r+b") as f:
            f.seek(-len(buf), 2)
            f.write(buf)
    return corrected + repair_tangent_lights(path)


def repair_tangent_lights(path):
    """Split only singular Mikk corners whose basis inverts a +U or +V light.

    Blender's fallback can inherit a neighbour's frame on needle triangles.
    Preserve the VXM convention (+V goes towards decreasing image row).
    """
    from aaa_audit import glb_chunks
    from vxm2_compile import _glb_read_accessor
    doc,original = glb_chunks(path)
    buf = bytearray(original)
    fixed = 0

    def replace(index, array):
        # Accessors can be shared by several materials on a Blender mesh.
        acc = dict(doc["accessors"][index], count=len(array), byteOffset=0,
                   bufferView=len(doc["bufferViews"]))
        for key, op in (("min", np.min), ("max", np.max)):
            if key in acc:
                acc[key] = op(array.reshape(len(array), -1), axis=0).tolist()
        buf.extend(bytes(-len(buf)%4))
        doc["bufferViews"].append(dict(buffer=0,byteOffset=len(buf),byteLength=array.nbytes))
        buf.extend(array.tobytes())
        doc["accessors"].append(acc)
        return len(doc["accessors"])-1

    for mesh in doc["meshes"]:
        for prim in mesh["primitives"]:
            attr = prim["attributes"]
            values = {k:_glb_read_accessor(doc,original,i) for k,i in attr.items()}
            f = _glb_read_accessor(doc,original,prim["indices"]).reshape(-1,3)
            p,n,u,t = [values[k][f].astype(float) for k in ("POSITION","NORMAL","TEXCOORD_0","TANGENT")]
            d, e = u[:,1:]-u[:,:1], p[:,1:]-p[:,:1]
            det = np.linalg.det(d)
            face = np.cross(e[:,0],e[:,1])
            normal,tan = n.mean(1),t[:,:,:3].mean(1)
            w = -np.sign(det*(face*normal).sum(1))
            du,dv = (np.linalg.pinv(d) @ e).transpose(1,0,2)
            bad = ((t[:,:,3]!=w[:,None]).any(1) | ((tan*du).sum(1)<=0) |
                   ((np.cross(normal,tan)*dv).sum(1)*w>=0))
            bad &= (u[:,:,1].min(1)>.209) & (abs(det)>1e-14) & (np.linalg.norm(face,axis=1)>1e-10)
            # Split first, then remap every stream with the same referenced indices.
            # Use u32 before appending corners so a u16 primitive can grow past 65535.
            ids = f[bad].ravel()
            start = len(values["POSITION"])
            f = f.astype("<u4")
            f[bad] = np.arange(start,start+len(ids)).reshape(-1,3)
            used, inverse = np.unique(f.ravel(), return_inverse=True)
            if not len(ids) and len(used) == start:
                continue
            nn = n[bad]
            u_dir = du[bad,None,:]-nn*(nn*du[bad,None,:]).sum(2,keepdims=True)
            u_dir /= np.maximum(1e-15,np.linalg.norm(u_dir,axis=2,keepdims=True))
            # Polar-bisector frame aligns tangent with BOTH +U (du) and +V (-dv x n) on skewed triangles!
            v_tan = -w[bad,None,None]*np.cross(dv[bad,None,:],nn)
            v_norm = np.linalg.norm(v_tan,axis=2,keepdims=True)
            v_dir = np.where(v_norm>1e-12,v_tan/np.maximum(1e-15,v_norm),u_dir)
            bisect = u_dir + v_dir
            b_norm = np.linalg.norm(bisect,axis=2,keepdims=True)
            tangent = np.where(b_norm>1e-9,bisect/np.maximum(1e-15,b_norm),u_dir)
            for key,arr in values.items():
                extra = arr[ids].copy()
                if key=="TANGENT":
                    extra[:,:3] = tangent.reshape(-1,3)
                    extra[:,3] = np.repeat(w[bad],3)
                attr[key] = replace(attr[key], np.concatenate([arr,extra])[used])
            f = inverse.astype("<u4")
            prim["indices"] = replace(prim["indices"],f)
            doc["accessors"][prim["indices"]].update(componentType=5125,min=[int(f.min())],max=[int(f.max())])
            fixed += len(ids)
    if len(buf) != len(original):
        buf.extend(bytes(-len(buf)%4))
        doc["buffers"] = [dict(byteLength=len(buf))]
        meta = json.dumps(doc,separators=(",",":")).encode()
        meta += b" "*(-len(meta)%4)
        path.write_bytes(struct.pack("<4sIII4s",b"glTF",2,28+len(meta)+len(buf),len(meta),b"JSON")+
                         meta+struct.pack("<I4s",len(buf),b"BIN\0")+buf)
    return fixed


def embed_maps(path, maps):
    """Rebuild the GLB image views, removing stale payloads without touching accessors."""
    from aaa_audit import glb_chunks, view_bytes
    path = Path(path)
    doc, old = glb_chunks(path)
    old_images = {img["bufferView"] for img in doc.get("images", []) if "bufferView" in img}
    views, remap, buf = [], {}, bytearray()

    def append(blob, view):
        buf.extend(bytes(-len(buf) % 4))
        views.append(dict(view, buffer=0, byteOffset=len(buf), byteLength=len(blob)))
        buf.extend(blob)
        return len(views)-1

    for idx, view in enumerate(doc["bufferViews"]):
        if idx not in old_images:
            remap[idx] = append(view_bytes(doc, old, idx), view)
    for acc in doc["accessors"]:
        if "sparse" in acc:
            raise ValueError("Sparse GLB export unsupported")
        acc["bufferView"] = remap[acc["bufferView"]]
    doc["images"], doc["textures"] = [], []
    for i, key in enumerate(MAPS):
        src = Path(maps[key])
        with Image.open(src) as image:
            if image.format != "PNG":
                raise ValueError(f"{key} must be PNG")
            image.verify()
        doc["images"].append(dict(name=key, mimeType="image/png", bufferView=append(src.read_bytes(), {})))
        doc["textures"].append(dict(source=i))
    for mat in doc["materials"]:
        mat["pbrMetallicRoughness"] = dict(baseColorTexture=dict(index=0), metallicRoughnessTexture=dict(index=2))
        mat.update(normalTexture=dict(index=1), occlusionTexture=dict(index=2),
                   emissiveTexture=dict(index=3), emissiveFactor=[1.,1.,1.])
    doc["bufferViews"] = views
    doc["buffers"] = [dict(byteLength=len(buf))]
    buf.extend(bytes(-len(buf) % 4))
    meta = json.dumps(doc, separators=(",", ":")).encode()
    meta += b" "*(-len(meta) % 4)
    header = struct.pack("<4sIII4s", b"glTF", 2, 28+len(meta)+len(buf), len(meta), b"JSON")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(header+meta+struct.pack("<I4s", len(buf), b"BIN\0")+buf)
    Path(tmp.name).replace(path)


def material_record(mat):
    """Snapshot the final graph after panel copies, enamel and chip overrides."""
    nodes = mat.node_tree.nodes
    info = json.loads(mat.get("recipe", "{}"))
    info["team"] = "team" in mat.name.lower()
    info["inputs"] = {Path(n.image.filepath).name:sha(Path(n.image.filepath)) for n in nodes
                      if n.type == "TEX_IMAGE" and n.image and n.image.filepath}
    info["bumps"] = [dict(distance_m=n.inputs["Distance"].default_value,
                          strength=n.inputs["Strength"].default_value) for n in nodes if n.type=="BUMP"]
    if "PanelPigment" in nodes and "PanelMetal" in nodes:
        info["pigment_linear"] = list(nodes["PanelPigment"].outputs[0].default_value[:3])
        info["metallic"] = nodes["PanelMetal"].outputs[0].default_value
        rough = nodes["PanelRoughness"].inputs["A"]
        if not rough.is_linked:
            info["roughness"] = rough.default_value
        elif "PanelRange" in nodes:
            info["roughness_range"] = [nodes["PanelRange"].inputs[k].default_value
                                       for k in ("To Min", "To Max")]
    if "LinearGrain" in nodes:
        info["finish"]["grain"] = nodes["LinearGrain"].inputs[0].default_value
    if "ScoreEnable" in nodes:
        info["finish"]["scratches"] = bool(nodes["ScoreEnable"].outputs[0].default_value)
    if "pigment_srgb" in info:
        info["source_swatch_srgb"] = info.pop("pigment_srgb")
        info.pop("bump_distance_m")
        info.pop("bump_strength")
    return info


def smart_uv_and_bake_pbr(
    objects: list,
    out_dir: Path,
    tex_size: int = 1024,
    glb_name: str = "model.glb",
    turret_pivot: tuple[float, float, float] = (0.0, 0.0, 1.8),
    default_smooth_angle: float = 38.0,
    use_weighted_normals: bool = True,
    *, stage=None, emissive_size=None, jobs=4, surface=None,
) -> dict[str, Path]:
    """Apply modifiers, face-area weighted normals, hero-prioritized UV packing,
    Cycles GPU 4-map PBR baking (albedo, normal, orm, emissive), and GLB export.
    """
    import bpy
    from mathutils import Matrix, Vector

    out_dir.mkdir(parents=True, exist_ok=True)
    stage = stage or (lambda _: None)
    valid_objs = [o for o in objects if o is not None]
    if not valid_objs:
        raise ValueError("No geometry")
    stage("uv")
    for obj in valid_objs:
        apply_all_modifiers(obj)
        aaa_materials.chip_leading_edges(obj)
        ang = float(obj.get("smooth_angle", default_smooth_angle))
        set_smooth_normals(obj, ang)

    aaa_uv.mark_faces(valid_objs)
    records, parts = {}, []
    for obj in valid_objs:
        part = aaa_materials.bind_finish(obj)
        if part:
            parts.append(dict(part, materials=[m.name for m in obj.data.materials]))
        for mat in obj.data.materials:
            if mat and mat.name not in records:
                records[mat.name] = material_record(mat)
    (out_dir/"materials.json").write_text(json.dumps(dict(panels=records, parts=parts), indent=2), encoding="utf8")
    turret_tokens = ("turret", "cannon", "railgun", "barrel", "mantlet", "shield", "vls", "optic", "mast", "bustle", "cupola")
    def rotates(obj):
        if "frame" in obj:
            return obj["frame"] == "turret"
        name = obj.name.lower()
        return not name.startswith("hull_") and any(tok in name for tok in turret_tokens)

    hull_objs = [o for o in valid_objs if not rotates(o)]
    turret_objs = [o for o in valid_objs if rotates(o)]
    if surface:
        from aaa_panels import plan
        panels = plan(valid_objs, rotates, surface)
        (out_dir/"surface-plan.json").write_text(json.dumps(panels, indent=2), encoding="utf8")

    def _join_group(group: list, merged_name: str, pivot_xyz: tuple[float, float, float]):
        if not group:
            return None
        bpy.ops.object.select_all(action="DESELECT")
        for o in group:
            o.select_set(True)
        bpy.context.view_layer.objects.active = group[0]
        if len(group) > 1:
            bpy.ops.object.join()
        merged = bpy.context.view_layer.objects.active
        merged.name = merged_name
        merged.data.name = merged_name
        bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
        piv = Vector(pivot_xyz)
        merged.data.transform(Matrix.Translation(-piv))
        merged.location = piv
        if use_weighted_normals:
            wn = merged.modifiers.new("WeightedNormal", "WEIGHTED_NORMAL")
            wn.mode = "FACE_AREA"
            wn.weight = 100
            wn.keep_sharp = True
            apply_all_modifiers(merged)
        return merged

    merged_objs = []
    h_merged = _join_group(hull_objs, "hull_body", (0.0, 0.0, 0.0))
    if h_merged is not None:
        merged_objs.append(h_merged)
    t_merged = _join_group(turret_objs, "turret_body", turret_pivot)
    if t_merged is not None:
        merged_objs.append(t_merged)
    objects = merged_objs
    print(f"[aaa_blender_kit] Merged into {len(objects)} bake groups: {[o.name for o in objects]}", flush=True)

    # Unwrap at physical meter scale, down-weight micro/emissive components, then pack hero islands tightly!
    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.smart_project(
        angle_limit=math.radians(60.0),
        island_margin=0.0,
        area_weight=1.0,
        correct_aspect=True,
        scale_to_bounds=False,
    )
    bpy.ops.object.mode_set(mode="OBJECT")

    emitters = sorted({m for obj in objects for m in obj.data.materials
                       if m and "em_rgb" in m and aaa_materials.constant_emission(m)}, key=lambda m: m.name)
    if len(emitters) > 8:
        raise ValueError("V7 supports eight independent mip-5 swatches")

    for obj in objects:
        tri = obj.modifiers.new("TriangulateExport", "TRIANGULATE")
        tri.quad_method = "BEAUTY"
        tri.ngon_method = "BEAUTY"
        if hasattr(tri, "keep_custom_normals"):
            tri.keep_custom_normals = True
        apply_all_modifiers(obj)

    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    layout, restore, uv_stats = aaa_uv.layout(objects, tex_size, emitters, share_mirrors=not surface)
    (out_dir/"layout.json").write_text(json.dumps(uv_stats, indent=2))
    stage("bake")
    bake_side = tex_size*2
    triangles = np.concatenate(list(layout.values()))
    triangles = triangles[triangles[:,0,0]>=0]
    triangles[:,:,1] = 1-triangles[:,:,1]

    def make_target(name: str, srgb: bool):
        img = bpy.data.images.new(name, width=bake_side, height=bake_side, alpha=False, float_buffer=False)
        img.colorspace_settings.name = "sRGB" if srgb else "Non-Color"
        return img

    img_albedo = make_target("bake_albedo", True)
    img_normal = make_target("bake_normal", False)
    img_ao = make_target("bake_ao", False)
    img_rough = make_target("bake_rough", False)
    img_metal = make_target("bake_metal", False)
    img_emissive = make_target("bake_emissive", True)

    all_mats = set()
    for obj in objects:
        for slot in obj.material_slots:
            if slot.material and slot.material.node_tree:
                all_mats.add(slot.material)

    if not all_mats or any(not m or not m.node_tree for obj in objects for m in obj.data.materials):
        raise ValueError("Missing bake material")
    palette_only = all(aaa_materials.constant_emission(m) for m in all_mats)
    timings = {}
    scene = bpy.context.scene
    with bake_state(all_mats) as activate:
        scene.render.threads_mode = "FIXED"
        scene.render.threads = max(1, min(4, jobs))
        settings = scene.render.bake
        settings.margin = 1
        settings.use_clear = True
        settings.use_selected_to_active = False
        settings.normal_space = "TANGENT"
        settings.normal_r, settings.normal_g, settings.normal_b = "POS_X", "POS_Y", "POS_Z"

        def bake(image, kind, samples):
            activate(image)
            scene.cycles.samples = samples
            start = time.perf_counter()
            if "FINISHED" not in bpy.ops.object.bake(type=kind):
                raise RuntimeError(f"Bake cancelled {image.name}")
            timings[image.name] = time.perf_counter()-start

        for image, name in [(img_albedo, "Base Color"), (img_rough, "Roughness"), (img_metal, "Metallic")]:
            with aaa_materials.temporary_emission(all_mats, name):
                bake(image, "EMIT", 16)
        if not palette_only:
            bake(img_emissive, "EMIT", 8)
        else:
            timings[img_emissive.name] = 0.
        bake(img_normal, "NORMAL", 8)
        bake(img_ao, "AO", 64)
        if surface:
            from aaa_panels import probes
            contact = make_target("contact", False)
            with probes(all_mats, surface["model"].endswith("_t1")):
                # The turret moves. Never imprint its initial yaw into a hull seat.
                for index, frame in enumerate(objects):
                    for obj in objects:
                        obj.select_set(obj == frame)
                        obj.hide_render = obj != frame
                    bpy.context.view_layer.objects.active = frame
                    settings.use_clear = index == 0
                    try:
                        bake(contact, "EMIT", 4)
                        timings[frame.name+"_contact"] = timings.pop(contact.name)
                    finally:
                        for obj in objects:
                            obj.hide_render = False
                            obj.select_set(True)
                        bpy.context.view_layer.objects.active = objects[0]
    (out_dir/"bake.json").write_text(json.dumps(dict(seconds=timings, palette_only=palette_only,
                                                      bake_side=bake_side, atlas_side=tex_size), indent=2))
    if not palette_only:
        raise ValueError("V7 requires constant emission swatches")
    # Keep Cycles samples available for reproducible material iterations.
    work = out_dir/"samples"
    work.mkdir(exist_ok=True)
    for name, image in zip(("albedo","normal","ao","rough","metal"),
                           (img_albedo,img_normal,img_ao,img_rough,img_metal)):
        image.filepath_raw = str(work/(name+".png"))
        image.file_format = "PNG"
        image.save()
    if surface:
        contact.filepath_raw = str(work/"contact.png")
        contact.file_format = "PNG"
        contact.save()
    xyz, mats, normals, ids = [], [], [], []
    for obj,arr in layout.items():
        mesh = obj.data
        for face in mesh.polygons:
            if arr[face.index,0,0] >= 0:
                xyz.append([tuple(obj.matrix_world @ mesh.vertices[i].co) for i in face.vertices])
                mats.append(mesh.materials[face.material_index].name.split(".")[0])
                normals.append(tuple(face.normal))
                if surface:
                    ids.append(mesh.attributes["aaa_part"].data[face.index].value-1)
    np.savez(work/"surface.npz", uv=triangles, xyz=np.float32(xyz), materials=mats,
             normals=np.float32(normals), colors=[list(m["em_rgb"]) for m in emitters],
             **({"panel":np.int32(ids)} if surface else {}))
    restore()
    from aaa_surface import resolve
    # Standalone V8 builds use the same palette as the recipe runner.
    palette_side = emissive_size or (256 if tex_size == 4096 else tex_size)
    if not surface:
        paths = resolve(out_dir, tex_size, palette_side)
        stage("glb")
    p_glb = out_dir / glb_name
    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    # Export temporary named stubs. Keep the original material graphs intact.
    slots = [(slot, slot.material) for obj in objects for slot in obj.material_slots]
    stubs = {}
    try:
        for slot, mat in slots:
            if mat not in stubs:
                stubs[mat] = bpy.data.materials.new(mat.name)
            slot.material = stubs[mat]
        status = bpy.ops.export_scene.gltf(
            filepath=str(p_glb), export_format="GLB", use_selection=True, export_yup=True,
            export_normals=True, export_tangents=True, export_texcoords=True, export_materials="EXPORT")
        if "FINISHED" not in status:
            raise RuntimeError("GLB export cancelled")
    finally:
        for slot, mat in slots:
            slot.material = mat
        for stub in stubs.values():
            bpy.data.materials.remove(stub)
    print("Corrected GLB tangents", correct_export_tangents(p_glb), flush=True)
    if surface:
        stage("glb")
        from aaa_surface_v9 import resolve
        paths = resolve(out_dir, tex_size, palette_side, surface)
    p_emissive = paths["emissive"]
    embed_maps(p_glb, paths)
    with Image.open(p_emissive) as emitted:
        print(f"[aaa_blender_kit] Exported {p_glb}, PBR {tex_size}px, emission {emitted.width}px", flush=True)
    return {"glb": p_glb, **paths}
