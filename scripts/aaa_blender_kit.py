"""Reusable AAA 3D Hard-Surface / Organic Modeling + Nano Banana PBR Baking Kit (Blender bpy).

Produces game-ready smooth/chamfered/subdivided meshes with pixel-registered 2K PBR maps
(albedo.png, normal.png, orm.png, emissive.png) ready for `scripts/vxm2_compile.py`.

Key invariants learned from in-engine Bevy 0.19 (`Look::Diorama` ACES + `VXM2`) audit:
- All Blender shader RGB sockets are SCENE-LINEAR: always convert sRGB swatches via `srgb_to_linear`.
- Never apply negative linear `ShaderNodeBrightContrast` (clamps R/G < 0 into dark navy blotches).
- Extract registered micro-height & seam-roughness directly from each Nano Banana albedo tile so
  100% of normal-map grooves, cavity AO, and roughness shifts align pixel-for-pixel with seams.
- Separate coated satin armor (`metallic ~ 0.22..0.55`) from bare machined metal (`metallic ~ 0.88`,
  high F0 `sRGB >= 0.45`) and matte vulcanized rubber (`metallic ~ 0.02`, `roughness ~ 0.88`).
- Emissive materials bake dark absorptive glass into `albedo.png` (so dead wrecks power off cleanly)
  and two-tone electric blue-cyan (`R=0` surround + hot filament core) into `emissive.png` so ACES
  tonemapping preserves vivid cyan Bloom instead of desaturating to flat pastel white.

Run with:
    D:/rts-vox-tools/venv/Scripts/python.exe <builder_script.py>
"""
from __future__ import annotations

import math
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


def prepare_registered_detail_maps(
    albedo_path: Path,
    cache_dir: Path,
    size: int = 2048,
    deadzone: float = 0.016,
) -> tuple[Path, Path]:
    """Build pixel-registered 16-bit deadzoned seam-height & roughness maps from an albedo tile.

    CRITICAL ANTI-STATIC INVARIANT:
    - Any 8-bit height map or per-pixel random noise differentiated by Cycles `ShaderNodeBump` creates
      +-25 deg TV-static normal quantization noise across flat armor plates!
    - By deadzoning flat plate luminance noise to exact constant `0.86000` in `float32`, smoothing
      grooves with periodic `scipy.ndimage.gaussian_filter`, and saving `uint16` (`I;16`, 0..65535),
      flat armor plates bake 100% mirror-clean `#8080FF` normals while panel seams & fasteners get
      razor-sharp anti-aliased bevel relief!
    """
    cache_dir.mkdir(parents=True, exist_ok=True)
    stem = f"{albedo_path.stem}_{size}"
    out_h = cache_dir / f"{stem}_reg_height16.png"
    out_r = cache_dir / f"{stem}_reg_rough_delta.png"

    im = Image.open(albedo_path).convert("RGB").resize((size, size), Image.Resampling.LANCZOS)
    lum = np.asarray(im.convert("L"), dtype=np.float32) / 255.0

    # Strip 1-pixel JPEG block artifacts while keeping seam crispness (periodic wrap!)
    lum_clean = gaussian_filter(lum, sigma=1.15, mode="wrap")
    blur_broad = gaussian_filter(lum_clean, sigma=max(8.0, size / 48.0), mode="wrap")

    # Deadzone flat plate regions so `dH/du == dH/dv == 0.0` everywhere outside real dark grooves/rivets!
    seam_dip = np.clip((blur_broad - lum_clean - deadzone) / 0.16, 0.0, 1.0)
    seam_smooth = gaussian_filter(seam_dip, sigma=1.10, mode="wrap")

    # Subtle bevel highlight lip adjacent to deep seams (smooth C-infinity float32 derivative)
    bevel_lip = np.clip((lum_clean - blur_broad - deadzone * 1.2) / 0.14, 0.0, 0.25)
    lip_smooth = gaussian_filter(bevel_lip, sigma=1.25, mode="wrap")

    height = np.clip(0.84 - 0.72 * seam_smooth + 0.10 * lip_smooth, 0.0, 1.0)
    rough_delta = np.clip(0.44 + 0.48 * seam_smooth - 0.08 * lip_smooth, 0.0, 1.0)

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
        scene.render.threads = 8
        print("[aaa_blender_kit] Cycles using CPU (8 threads)", flush=True)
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


def apply_all_modifiers(obj) -> None:
    import bpy

    bpy.context.view_layer.objects.active = obj
    obj.select_set(True)
    for mod in list(obj.modifiers):
        try:
            bpy.ops.object.modifier_apply(modifier=mod.name)
        except Exception as exc:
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
):
    """Build a watertight lofted solid from ordered 3D rings with outward-guaranteed normals."""
    import bmesh

    bm = bmesh.new()
    ring_verts = [[bm.verts.new(p) for p in ring] for ring in rings]
    n_pts = len(rings[0])
    for r_i in range(len(ring_verts) - 1):
        a = ring_verts[r_i]
        b = ring_verts[r_i + 1]
        for k in range(n_pts):
            k2 = (k + 1) % n_pts
            try:
                bm.faces.new((a[k], a[k2], b[k2], b[k]))
            except ValueError:
                pass
    if cap_ends and len(ring_verts) >= 2:
        for end_rv in (list(reversed(ring_verts[0])), list(ring_verts[-1])):
            try:
                f = bm.faces.new(end_rv)
                # Triangulate/poke non-convex N-gon end caps cleanly if > 4 verts
                if len(end_rv) > 4:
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
    rib_thickness: float = 0.022,
    pane_recess: float = -0.012,
):
    """Build a true Goldberg dual hexagonal/pentagonal geodesic Quantum Shield Dome!

    Every hex cell has a raised glowing cyan lattice frame (`mat_lattice`, slot 0) and a
    recessed deep royal-blue quantum forcefield pane (`mat_pane`, slot 1), plus a bottom cap.
    """
    import bmesh
    from mathutils import Vector

    # Build base icosphere, then construct its dual (Goldberg hex/pent polyhedron!)
    src = bmesh.new()
    bmesh.ops.create_icosphere(src, subdivisions=subdivisions, radius=1.0)
    src.verts.ensure_lookup_table()
    src.faces.ensure_lookup_table()

    dual = bmesh.new()
    face_centers = [dual.verts.new(f.calc_center_median().normalized()) for f in src.faces]
    face_map = {f.index: face_centers[i] for i, f in enumerate(src.faces)}

    for v in src.verts:
        if v.co.z < -0.06:
            continue
        linked = list(v.link_faces)
        if len(linked) < 3:
            continue
        n = v.co.normalized()
        ref = Vector((1.0, 0.0, 0.0)) if abs(n.x) < 0.9 else Vector((0.0, 1.0, 0.0))
        u_ax = n.cross(ref).normalized()
        v_ax = n.cross(u_ax).normalized()

        def _ang(f):
            d = f.calc_center_median() - v.co
            return math.atan2(d.dot(v_ax), d.dot(u_ax))

        linked.sort(key=_ang)
        poly_vs = [face_map[f.index] for f in linked]
        try:
            f_new = dual.faces.new(poly_vs)
            f_new.material_index = 0
        except ValueError:
            pass
    src.free()

    # Clamp lower rim flat to z=0 and scale to (rx, ry, rz)
    unused = [v for v in dual.verts if not v.link_faces]
    if unused:
        bmesh.ops.delete(dual, geom=unused, context="VERTS")
    for v in dual.verts:
        z_clamped = max(0.0, v.co.z)
        v.co.x = center[0] + v.co.x * rx
        v.co.y = center[1] + v.co.y * ry
        v.co.z = center[2] + z_clamped * rz

    bmesh.ops.recalc_face_normals(dual, faces=dual.faces)
    dome_faces = list(dual.faces)
    # Inset each hexagonal cell: outer frame stays material 0 (hot cyan lattice), inner pane becomes material 1 (deep quantum blue)
    res = bmesh.ops.inset_individual(
        dual,
        faces=dome_faces,
        thickness=rib_thickness,
        depth=pane_recess,
        use_even_offset=True,
    )
    frame_set = set(res.get("faces", []))
    for f in dual.faces:
        f.material_index = 0 if f in frame_set else 1

    # Close bottom rim loops so dome is solid for voxelization
    boundary_edges = [e for e in dual.edges if len(e.link_faces) == 1]
    if boundary_edges:
        bmesh.ops.contextual_create(dual, geom=boundary_edges)

    obj = create_mesh_object(name, dual, mat_lattice)
    obj.data.materials.append(mat_pane)
    obj["smooth_angle"] = 48.0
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
    edge_wear: float = 0.08,
    edge_srgb: tuple[float, float, float] = (0.62, 0.66, 0.72),
    cavity_darken: float = 0.28,
    bump_strength: float = 0.22,
    bump_distance: float = 0.005,
    emissive_srgb: tuple[float, float, float] | None = None,
    emissive_strength: float = 0.0,
):
    """Create a physically calibrated Blender PBR shader with exact sRGB->Linear math and 16-bit zero-static relief."""
    import bpy

    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])

    # Pure Quantum Emissive shader: dark absorptive base color (powers off cleanly when dead)
    # + saturated sRGB emission (preserves vivid electric blue-cyan Bloom under ACES!)
    if emissive_srgb is not None and emissive_strength > 0.0:
        mat["is_emissive"] = True
        dark_glass_lin = srgb_to_linear((0.04, 0.07, 0.11))
        em_lin = srgb_to_linear(emissive_srgb)
        scale = max(0.05, min(1.0, emissive_strength))
        baked_em = (em_lin[0] * scale, em_lin[1] * scale, em_lin[2] * scale)
        bsdf.inputs["Base Color"].default_value = (*dark_glass_lin, 1.0)
        bsdf.inputs["Roughness"].default_value = 0.14
        bsdf.inputs["Metallic"].default_value = 0.04
        if "Emission Color" in bsdf.inputs:
            bsdf.inputs["Emission Color"].default_value = (*baked_em, 1.0)
            bsdf.inputs["Emission Strength"].default_value = 1.0
        else:
            bsdf.inputs["Emission"].default_value = (*baked_em, 1.0)
        return mat

    base_lin = srgb_to_linear(base_srgb)
    edge_lin = srgb_to_linear(edge_srgb)

    tex_coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (tex_scale, tex_scale, tex_scale)
    nt.links.new(tex_coord.outputs["Object"], mapping.inputs["Vector"])

    reg_h_path = None
    reg_r_path = None
    if albedo_path is not None and albedo_path.exists():
        c_dir = reg_cache_dir or (albedo_path.parent / "_reg_cache")
        reg_h_path, reg_r_path = prepare_registered_detail_maps(albedo_path, c_dir)

        img = bpy.data.images.load(str(albedo_path), check_existing=True)
        tex_img = nt.nodes.new("ShaderNodeTexImage")
        tex_img.image = img
        tex_img.projection = "BOX"
        tex_img.projection_blend = 0.08
        nt.links.new(mapping.outputs["Vector"], tex_img.inputs["Vector"])

        # 16-bit deadzoned height map: flat plates == 0.84000, seams dip smoothly to ~0.12
        h_img = bpy.data.images.load(str(reg_h_path), check_existing=True)
        h_img.colorspace_settings.name = "Non-Color"
        h_tex = nt.nodes.new("ShaderNodeTexImage")
        h_tex.image = h_img
        h_tex.projection = "BOX"
        h_tex.projection_blend = 0.08
        h_tex.interpolation = "Cubic"
        nt.links.new(mapping.outputs["Vector"], h_tex.inputs["Vector"])

        # Detail multiplier: dark seams dip to (1 - cavity_darken), flat plates stay right near 1.0
        det_range = nt.nodes.new("ShaderNodeMapRange")
        det_range.inputs["From Min"].default_value = 0.14
        det_range.inputs["From Max"].default_value = 0.86
        det_range.inputs["To Min"].default_value = max(0.30, 1.0 - cavity_darken)
        det_range.inputs["To Max"].default_value = 1.0 + 0.08 * albedo_contrast
        nt.links.new(h_tex.outputs["Color"], det_range.inputs["Value"])

        # Keep 88% pure calibrated satin base_lin + 12% subtle panel hue nuance (zero JPEG blotches!)
        hue_mix = nt.nodes.new("ShaderNodeMix")
        hue_mix.data_type = "RGBA"
        hue_mix.blend_type = "MIX"
        hue_mix.inputs["Factor"].default_value = 0.88
        hue_mix.inputs["B"].default_value = (*base_lin, 1.0)
        nt.links.new(tex_img.outputs["Color"], hue_mix.inputs["A"])

        cav_mul = nt.nodes.new("ShaderNodeMix")
        cav_mul.data_type = "RGBA"
        cav_mul.blend_type = "MULTIPLY"
        cav_mul.inputs["Factor"].default_value = 1.0
        nt.links.new(hue_mix.outputs["Result"], cav_mul.inputs["A"])
        nt.links.new(det_range.outputs["Result"], cav_mul.inputs["B"])
        pre_ao_color = cav_mul.outputs["Result"]
        height_sock = h_tex.outputs["Color"]
    else:
        rgb_node = nt.nodes.new("ShaderNodeRGB")
        rgb_node.outputs["Color"].default_value = (*base_lin, 1.0)
        pre_ao_color = rgb_node.outputs["Color"]
        height_sock = None

    # Subtle 15% crevice grounding in Albedo (real geometric AO lives in ORM R-channel — NO double-black crush!)
    ao_node = nt.nodes.new("ShaderNodeAmbientOcclusion")
    ao_node.samples = 12
    ao_node.inputs["Distance"].default_value = 0.40
    ao_ramp = nt.nodes.new("ShaderNodeValToRGB")
    ao_ramp.color_ramp.elements[0].position = 0.08
    ao_ramp.color_ramp.elements[0].color = (0.80, 0.80, 0.82, 1.0)
    ao_ramp.color_ramp.elements[1].position = 0.72
    ao_ramp.color_ramp.elements[1].color = (1.0, 1.0, 1.0, 1.0)
    nt.links.new(ao_node.outputs["AO"], ao_ramp.inputs["Fac"])

    ao_mul = nt.nodes.new("ShaderNodeMix")
    ao_mul.data_type = "RGBA"
    ao_mul.blend_type = "MULTIPLY"
    ao_mul.inputs["Factor"].default_value = 0.80
    nt.links.new(pre_ao_color, ao_mul.inputs["A"])
    nt.links.new(ao_ramp.outputs["Color"], ao_mul.inputs["B"])

    # Ultra-clean sharp-corner metallic catchlight (high 0.572..0.630 threshold so flat/bevel faces NEVER mottle!)
    if edge_wear > 0.01:
        geom = nt.nodes.new("ShaderNodeNewGeometry")
        edge_ramp = nt.nodes.new("ShaderNodeValToRGB")
        edge_ramp.color_ramp.elements[0].position = 0.572
        edge_ramp.color_ramp.elements[0].color = (0.0, 0.0, 0.0, 1.0)
        edge_ramp.color_ramp.elements[1].position = 0.630
        edge_ramp.color_ramp.elements[1].color = (edge_wear, edge_wear, edge_wear, 1.0)
        nt.links.new(geom.outputs["Pointiness"], edge_ramp.inputs["Fac"])

        wear_mix = nt.nodes.new("ShaderNodeMix")
        wear_mix.data_type = "RGBA"
        wear_mix.blend_type = "MIX"
        wear_mix.inputs["B"].default_value = (*edge_lin, 1.0)
        nt.links.new(edge_ramp.outputs["Color"], wear_mix.inputs["Factor"])
        nt.links.new(ao_mul.outputs["Result"], wear_mix.inputs["A"])
        nt.links.new(wear_mix.outputs["Result"], bsdf.inputs["Base Color"])
    else:
        nt.links.new(ao_mul.outputs["Result"], bsdf.inputs["Base Color"])

    # Registered Roughness variation (crevices rougher, flat plates true to calibrated satin `roughness`)
    if reg_r_path is not None and reg_r_path.exists():
        r_img = bpy.data.images.load(str(reg_r_path), check_existing=True)
        r_img.colorspace_settings.name = "Non-Color"
        r_tex = nt.nodes.new("ShaderNodeTexImage")
        r_tex.image = r_img
        r_tex.projection = "BOX"
        r_tex.projection_blend = 0.08
        nt.links.new(mapping.outputs["Vector"], r_tex.inputs["Vector"])

        r_map = nt.nodes.new("ShaderNodeMapRange")
        r_map.inputs["From Min"].default_value = 0.0
        r_map.inputs["From Max"].default_value = 1.0
        r_map.inputs["To Min"].default_value = max(0.10, roughness - 0.06)
        r_map.inputs["To Max"].default_value = min(0.96, roughness + 0.16)
        nt.links.new(r_tex.outputs["Color"], r_map.inputs["Value"])
        nt.links.new(r_map.outputs["Result"], bsdf.inputs["Roughness"])
    else:
        bsdf.inputs["Roughness"].default_value = roughness

    bsdf.inputs["Metallic"].default_value = metallic

    # 16-bit Deadzoned Micro-Seam Bump (5mm crisp bevel grooves, ZERO flat-plate static!)
    if height_sock is not None and bump_strength > 0.01:
        bump = nt.nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = min(0.40, bump_strength)
        bump.inputs["Distance"].default_value = bump_distance
        nt.links.new(height_sock, bump.inputs["Height"])
        nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])

    return mat


def _prioritize_hero_uv_components(objects: list) -> None:
    """Scale down UVs of flat-color emissives and tiny micro-hardware components (< 0.20 m^2)
    before `uv.pack_islands` so hero hull/turret/pod/railgun armor plates get ~3x higher texel density!
    """
    import bmesh

    for obj in objects:
        bm = bmesh.new()
        bm.from_mesh(obj.data)
        uv_layer = bm.loops.layers.uv.active
        if uv_layer is None:
            bm.free()
            continue
        bm.verts.ensure_lookup_table()
        slots = obj.material_slots
        emissive_slots = {
            idx
            for idx, sl in enumerate(slots)
            if sl.material is not None and bool(sl.material.get("is_emissive", False))
        }

        visited = set()
        for v_seed in bm.verts:
            if v_seed.index in visited:
                continue
            stack = [v_seed]
            visited.add(v_seed.index)
            comp_faces = set()
            while stack:
                v = stack.pop()
                for f in v.link_faces:
                    comp_faces.add(f)
                for e in v.link_edges:
                    ov = e.other_vert(v)
                    if ov.index not in visited:
                        visited.add(ov.index)
                        stack.append(ov)
            if not comp_faces:
                continue

            area_3d = sum(f.calc_area() for f in comp_faces)
            all_emissive = all(f.material_index in emissive_slots for f in comp_faces)
            if all_emissive:
                uv_scale = 0.25
            elif area_3d < 0.08:
                uv_scale = 0.38
            elif area_3d < 0.24:
                uv_scale = 0.62
            else:
                uv_scale = 1.0

            if uv_scale < 0.99:
                for f in comp_faces:
                    for loop in f.loops:
                        loop[uv_layer].uv *= uv_scale

        bm.to_mesh(obj.data)
        bm.free()
        obj.data.update()


def smart_uv_and_bake_pbr(
    objects: list,
    out_dir: Path,
    tex_size: int = 1024,
    glb_name: str = "model.glb",
    turret_pivot: tuple[float, float, float] = (0.0, 0.0, 1.8),
    default_smooth_angle: float = 38.0,
    use_weighted_normals: bool = True,
) -> dict[str, Path]:
    """Apply modifiers, face-area weighted normals, hero-prioritized UV packing,
    Cycles GPU 4-map PBR baking (albedo, normal, orm, emissive), and GLB export.
    """
    import bpy
    from mathutils import Matrix, Vector

    out_dir.mkdir(parents=True, exist_ok=True)
    valid_objs = [o for o in objects if o is not None]
    for obj in valid_objs:
        apply_all_modifiers(obj)
        ang = float(obj.get("smooth_angle", default_smooth_angle))
        set_smooth_normals(obj, ang)

    turret_tokens = ("turret", "cannon", "railgun", "barrel", "mantlet", "shield", "vls", "optic", "mast", "bustle", "cupola")
    hull_objs = [o for o in valid_objs if not any(tok in o.name.lower() for tok in turret_tokens)]
    turret_objs = [o for o in valid_objs if any(tok in o.name.lower() for tok in turret_tokens)]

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
        angle_limit=math.radians(72.0),
        island_margin=0.0,
        area_weight=1.0,
        correct_aspect=True,
        scale_to_bounds=False,
    )
    bpy.ops.object.mode_set(mode="OBJECT")

    _prioritize_hero_uv_components(objects)

    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.pack_islands(rotate=True, scale=True, margin=0.0012)
    bpy.ops.object.mode_set(mode="OBJECT")

    def make_target(name: str, srgb: bool):
        img = bpy.data.images.new(name, width=tex_size, height=tex_size, alpha=False, float_buffer=False)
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
            if slot.material and slot.material.use_nodes:
                all_mats.add(slot.material)

    bake_nodes = []
    for mat in all_mats:
        nt = mat.node_tree
        bn = nt.nodes.new("ShaderNodeTexImage")
        bn.name = "__BAKE_TARGET__"
        bake_nodes.append((nt, bn))

    def activate_target(img) -> None:
        for nt, bn in bake_nodes:
            bn.image = img
            for n in nt.nodes:
                n.select = False
            bn.select = True
            nt.nodes.active = bn

    scene = bpy.context.scene
    scene.render.bake.margin = max(3, tex_size // 512)
    scene.render.bake.use_clear = True
    # Explicitly enforce OpenGL (+X, +Y, +Z) tangent-space normal map convention!
    scene.render.bake.normal_space = "TANGENT"
    scene.render.bake.normal_r = "POS_X"
    scene.render.bake.normal_g = "POS_Y"
    scene.render.bake.normal_b = "POS_Z"

    def bake_channel_via_emit(target_img, input_name: str, default_val) -> None:
        saved_links = []
        temp_emits = []
        for mat in all_mats:
            nt = mat.node_tree
            out = next((n for n in nt.nodes if n.type == "OUTPUT_MATERIAL"), None)
            bsdf = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
            if not out or not bsdf:
                continue
            for l in list(out.inputs["Surface"].links):
                saved_links.append((nt, l.from_socket, l.to_socket))
                nt.links.remove(l)
            em = nt.nodes.new("ShaderNodeEmission")
            temp_emits.append((nt, em))
            inp = bsdf.inputs.get(input_name)
            if inp is not None and inp.links:
                nt.links.new(inp.links[0].from_socket, em.inputs["Color"])
            elif inp is not None:
                v = inp.default_value
                if isinstance(v, (float, int)):
                    em.inputs["Color"].default_value = (float(v), float(v), float(v), 1.0)
                else:
                    em.inputs["Color"].default_value = tuple(v)[:4] if len(v) >= 4 else (*tuple(v)[:3], 1.0)
            else:
                em.inputs["Color"].default_value = default_val
            nt.links.new(em.outputs["Emission"], out.inputs["Surface"])

        activate_target(target_img)
        scene.cycles.samples = 16
        bpy.ops.object.bake(type="EMIT")

        for nt, em in temp_emits:
            nt.nodes.remove(em)
        for nt, f_sock, t_sock in saved_links:
            nt.links.new(f_sock, t_sock)

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Albedo...", flush=True)
    bake_channel_via_emit(img_albedo, "Base Color", (0.2, 0.2, 0.2, 1.0))

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Roughness...", flush=True)
    bake_channel_via_emit(img_rough, "Roughness", (0.45, 0.45, 0.45, 1.0))

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Metallic...", flush=True)
    bake_channel_via_emit(img_metal, "Metallic", (0.0, 0.0, 0.0, 1.0))

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Emissive...", flush=True)
    activate_target(img_emissive)
    scene.cycles.samples = 8
    bpy.ops.object.bake(type="EMIT")

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Tangent Normal...", flush=True)
    activate_target(img_normal)
    scene.cycles.samples = 8
    bpy.ops.object.bake(type="NORMAL")

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Ambient Occlusion...", flush=True)
    if hasattr(scene.world, "light_settings"):
        scene.world.light_settings.distance = 1.4
    activate_target(img_ao)
    scene.cycles.samples = 24
    bpy.ops.object.bake(type="AO")

    for nt, bn in bake_nodes:
        nt.nodes.remove(bn)

    p_albedo = out_dir / "albedo.png"
    p_normal = out_dir / "normal.png"
    p_orm = out_dir / "orm.png"
    p_emissive = out_dir / "emissive.png"

    def save_img(b_img, path: Path) -> np.ndarray:
        b_img.filepath_raw = str(path)
        b_img.file_format = "PNG"
        b_img.save()
        return np.asarray(Image.open(path).convert("RGBA"), dtype=np.uint8)

    alb_arr = save_img(img_albedo, p_albedo)
    save_img(img_normal, p_normal)
    save_img(img_emissive, p_emissive)
    ao_arr = save_img(img_ao, out_dir / "_tmp_ao.png")
    r_arr = save_img(img_rough, out_dir / "_tmp_rough.png")
    m_arr = save_img(img_metal, out_dir / "_tmp_metal.png")

    # Prevent pitch-black AO=0 artifacts on tight mechanical joints while keeping deep cavity shading [64..255]
    baked_mask = (alb_arr[..., :3].max(axis=-1) > 0) | (r_arr[..., 0] > 0)
    ao_clean = np.where(baked_mask, np.clip(58.0 + ao_arr[..., 0].astype(np.float32) * (197.0 / 255.0), 58, 255), 255).astype(np.uint8)
    r_clean = np.where(baked_mask, np.clip(r_arr[..., 0], 18, 250), 128).astype(np.uint8)
    m_clean = np.where(baked_mask, m_arr[..., 0], 0).astype(np.uint8)

    orm_rgb = np.stack([ao_clean, r_clean, m_clean], axis=-1)
    Image.fromarray(orm_rgb, mode="RGB").save(p_orm)
    for tmp in ("_tmp_ao.png", "_tmp_rough.png", "_tmp_metal.png"):
        (out_dir / tmp).unlink(missing_ok=True)

    p_glb = out_dir / glb_name
    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    bpy.ops.export_scene.gltf(
        filepath=str(p_glb),
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_normals=True,
        export_tangents=False,
        export_texcoords=True,
        export_materials="PLACEHOLDER",
    )
    print(f"[aaa_blender_kit] Exported {p_glb} + 4x {tex_size}px PBR PNGs", flush=True)
    return {"glb": p_glb, "albedo": p_albedo, "normal": p_normal, "orm": p_orm, "emissive": p_emissive}
