"""Reusable AAA 3D Hard-Surface / Organic Modeling + Nano Banana PBR Baking Kit (Blender bpy).

Produces game-ready smooth/beveled/subdivided meshes with baked 2K PBR maps
(albedo.png, normal.png, orm.png, emissive.png) ready for `scripts/vxm2_compile.py`.

Run with:
    D:/rts-vox-tools/venv/Scripts/python.exe <builder_script.py>
"""
from __future__ import annotations

import math
from pathlib import Path
import numpy as np
from PIL import Image


def generate_normal_and_ao_from_height(
    height_path: Path,
    out_normal: Path,
    out_ao: Path,
    strength: float = 3.2,
    size: int = 1024,
) -> tuple[Path, Path]:
    """Convert a Nano Banana grayscale height map into a crisp tangent-space normal map + micro-AO."""
    im = Image.open(height_path).convert("L").resize((size, size), Image.Resampling.LANCZOS)
    h = np.asarray(im, dtype=np.float32) / 255.0

    # Periodic Sobel gradients for seamless tiling
    h_l = np.roll(h, 1, axis=1)
    h_r = np.roll(h, -1, axis=1)
    h_u = np.roll(h, 1, axis=0)
    h_d = np.roll(h, -1, axis=0)
    h_ul = np.roll(h_u, 1, axis=1)
    h_ur = np.roll(h_u, -1, axis=1)
    h_dl = np.roll(h_d, 1, axis=1)
    h_dr = np.roll(h_d, -1, axis=1)

    dx = ((h_ur + 2.0 * h_r + h_dr) - (h_ul + 2.0 * h_l + h_dl)) * strength
    dy = ((h_dl + 2.0 * h_d + h_dr) - (h_ul + 2.0 * h_u + h_ur)) * strength

    nx = -dx
    ny = -dy
    nz = np.ones_like(h)
    inv_len = 1.0 / np.sqrt(nx * nx + ny * ny + nz * nz + 1e-8)
    nx *= inv_len
    ny *= inv_len
    nz *= inv_len

    n_rgb = np.stack(
        [
            np.clip((nx * 0.5 + 0.5) * 255.0, 0, 255),
            np.clip((ny * 0.5 + 0.5) * 255.0, 0, 255),
            np.clip((nz * 0.5 + 0.5) * 255.0, 0, 255),
        ],
        axis=-1,
    ).astype(np.uint8)
    out_normal.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(n_rgb, mode="RGB").save(out_normal)

    # Cavity micro-AO: dark crevices stay dark, raised plates near white
    ao = np.clip(0.32 + 0.72 * np.power(h, 0.7), 0.15, 1.0)
    ao_u8 = (ao * 255.0).astype(np.uint8)
    Image.fromarray(ao_u8, mode="L").save(out_ao)
    return out_normal, out_ao


def reset_scene() -> None:
    import bpy

    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    # Prefer GPU (OPTIX / CUDA on RTX 5090), fall back cleanly to CPU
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
    """Apply smooth shading with sharp edge splitting by angle (Blender 4.x/5.x safe)."""
    import bpy
    import bmesh

    mesh = obj.data
    # Shade smooth on all polygons
    mesh.polygons.foreach_set("use_smooth", [True] * len(mesh.polygons))
    # Add Edge Split or Weighted Normal modifier for razor-sharp hard-surface edges + smooth curves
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


def add_bevel(obj, width: float = 0.03, segments: int = 2, angle_deg: float = 30.0) -> None:
    mod = obj.modifiers.new("Bevel", "BEVEL")
    mod.width = width
    mod.segments = segments
    mod.limit_method = "ANGLE"
    mod.angle_limit = math.radians(angle_deg)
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


def boolean_cut(target, cutter, delete_cutter: bool = True) -> None:
    import bpy

    mod = target.modifiers.new("BoolCut", "BOOLEAN")
    mod.operation = "DIFFERENCE"
    mod.object = cutter
    mod.solver = "FAST" if hasattr(mod, "solver") else "EXACT"
    apply_all_modifiers(target)
    if delete_cutter:
        bpy.data.objects.remove(cutter, do_unlink=True)


def create_mesh_object(name: str, bm, material=None, collection=None):
    import bpy

    mesh = bpy.data.meshes.new(name)
    bm.normal_update()
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    (collection or bpy.context.scene.collection).objects.link(obj)
    if material is not None:
        obj.data.materials.append(material)
    return obj


def make_box(name: str, lo: tuple[float, float, float], hi: tuple[float, float, float], mat=None, bevel: float = 0.025, segs: int = 2):
    import bmesh
    from mathutils import Matrix

    bm = bmesh.new()
    cx = 0.5 * (lo[0] + hi[0])
    cy = 0.5 * (lo[1] + hi[1])
    cz = 0.5 * (lo[2] + hi[2])
    sx = max(1e-4, hi[0] - lo[0])
    sy = max(1e-4, hi[1] - lo[1])
    sz = max(1e-4, hi[2] - lo[2])
    bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation((cx, cy, cz)) @ Matrix.Diagonal((sx, sy, sz, 1.0)))
    obj = create_mesh_object(name, bm, mat)
    if bevel > 0.0:
        add_bevel(obj, bevel, segs)
    return obj


def make_loft(name: str, rings: list[list[tuple[float, float, float]]], mat=None, cap_ends: bool = True, subsurf: int = 0, bevel: float = 0.0):
    """Build a smooth or faceted lofted solid from ordered 3D rings (each ring same vertex count)."""
    import bmesh

    bm = bmesh.new()
    ring_verts = []
    for ring in rings:
        rv = [bm.verts.new(p) for p in ring]
        ring_verts.append(rv)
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
        try:
            bm.faces.new(list(reversed(ring_verts[0])))
        except ValueError:
            pass
        try:
            bm.faces.new(list(ring_verts[-1]))
        except ValueError:
            pass
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    obj = create_mesh_object(name, bm, mat)
    if bevel > 0.0:
        add_bevel(obj, bevel, 2)
    if subsurf > 0:
        add_subsurf(obj, subsurf)
    return obj


def make_lathe(
    name: str,
    profile_xr: list[tuple[float, float]],
    axis_origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    axis: str = "X",
    segments: int = 24,
    mat=None,
):
    """Revolve a 2D (along_axis, radius) profile around X, Y, or Z to make barrels, rings, domes."""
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
    return make_loft(name, rings, mat=mat, cap_ends=True)


def make_cylinder_between(
    name: str,
    p0: tuple[float, float, float],
    p1: tuple[float, float, float],
    r0: float,
    r1: float | None = None,
    segments: int = 18,
    mat=None,
):
    """Create a smooth cylinder / tapered piston between two 3D points."""
    from mathutils import Vector

    a = Vector(p0)
    b = Vector(p1)
    d = b - a
    length = d.length
    if length < 1e-5:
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
    return make_loft(name, rings, mat=mat, cap_ends=True)


def make_torus_ring(
    name: str,
    center: tuple[float, float, float],
    major_r: float,
    minor_r: float,
    axis: str = "X",
    major_seg: int = 32,
    minor_seg: int = 12,
    mat=None,
):
    """Create a closed ring/collar around X, Y, or Z axis (great for railgun accelerator coils)."""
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
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return create_mesh_object(name, bm, mat)


def make_dome(
    name: str,
    center: tuple[float, float, float],
    rx: float,
    ry: float,
    rz: float,
    subdivisions: int = 2,
    mat=None,
):
    """Create a geodesic hemisphere dome (perfect for active quantum shield emitter)."""
    import bmesh
    from mathutils import Matrix

    bm = bmesh.new()
    bmesh.ops.create_icosphere(bm, subdivisions=subdivisions, radius=1.0)
    # Keep upper hemisphere + flatten bottom slightly below z=0
    to_del = [v for v in bm.verts if v.co.z < -0.18]
    if to_del:
        bmesh.ops.delete(bm, geom=to_del, context="VERTS")
    for v in bm.verts:
        if v.co.z < 0.0:
            v.co.z = 0.0
        v.co.x = center[0] + v.co.x * rx
        v.co.y = center[1] + v.co.y * ry
        v.co.z = center[2] + v.co.z * rz
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return create_mesh_object(name, bm, mat)


def make_pbr_material(
    name: str,
    albedo_path: Path | None = None,
    height_path: Path | None = None,
    base_tint: tuple[float, float, float] = (0.45, 0.50, 0.56),
    metallic: float = 0.65,
    roughness: float = 0.42,
    tex_scale: float = 0.55,
    edge_wear: float = 0.55,
    ao_darken: float = 0.65,
    bump_strength: float = 0.45,
    emissive_rgb: tuple[float, float, float] | None = None,
    emissive_strength: float = 0.0,
):
    """Create a rich Substance-like Blender shader combining Nano Banana textures + Cycles AO + Edge Wear + Micro-Bump."""
    import bpy

    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])

    if emissive_rgb is not None and emissive_strength > 0.0:
        # Keep 8-bit bake saturated (HDR Bloom multiplier is applied in-engine via VXM2 emissive_strength)
        peak = max(1e-4, max(emissive_rgb))
        bake_scale = min(1.0, emissive_strength) / max(1.0, peak)
        baked_rgb = (emissive_rgb[0] * bake_scale, emissive_rgb[1] * bake_scale, emissive_rgb[2] * bake_scale)
        bsdf.inputs["Base Color"].default_value = (*baked_rgb, 1.0)
        bsdf.inputs["Roughness"].default_value = 0.14
        bsdf.inputs["Metallic"].default_value = 0.05
        if "Emission Color" in bsdf.inputs:
            bsdf.inputs["Emission Color"].default_value = (*baked_rgb, 1.0)
            bsdf.inputs["Emission Strength"].default_value = 1.0
        else:
            bsdf.inputs["Emission"].default_value = (*baked_rgb, 1.0)
        return mat

    tex_coord = nt.nodes.new("ShaderNodeTexCoord")
    mapping = nt.nodes.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (tex_scale, tex_scale, tex_scale)
    nt.links.new(tex_coord.outputs["Object"], mapping.inputs["Vector"])

    # 1. Base Albedo (Nano Banana box-projected seamless texture with high-contrast micro-detail)
    albedo_tex_sock = None
    if albedo_path is not None and albedo_path.exists():
        img = bpy.data.images.load(str(albedo_path), check_existing=True)
        tex_img = nt.nodes.new("ShaderNodeTexImage")
        tex_img.image = img
        tex_img.projection = "BOX"
        tex_img.projection_blend = 0.14
        nt.links.new(mapping.outputs["Vector"], tex_img.inputs["Vector"])
        albedo_tex_sock = tex_img.outputs["Color"]

        # Boost texture micro-contrast (seams, rivets, weathering stains)
        bc = nt.nodes.new("ShaderNodeBrightContrast")
        bc.inputs["Bright"].default_value = -0.06
        bc.inputs["Contrast"].default_value = 0.32
        nt.links.new(albedo_tex_sock, bc.inputs["Color"])

        tint_mix = nt.nodes.new("ShaderNodeMix")
        tint_mix.data_type = "RGBA"
        tint_mix.blend_type = "MULTIPLY"
        tint_mix.inputs["Factor"].default_value = 0.62
        tint_mix.inputs["B"].default_value = (*base_tint, 1.0)
        nt.links.new(bc.outputs["Color"], tint_mix.inputs["A"])
        color_socket = tint_mix.outputs["Result"]
    else:
        rgb_node = nt.nodes.new("ShaderNodeRGB")
        rgb_node.outputs["Color"].default_value = (*base_tint, 1.0)
        color_socket = rgb_node.outputs["Color"]

    # 2. Cycles Raytraced Ambient Occlusion (deep crevice grime & joint grounding)
    ao_node = nt.nodes.new("ShaderNodeAmbientOcclusion")
    ao_node.samples = 16
    ao_node.inputs["Distance"].default_value = 0.72
    ao_ramp = nt.nodes.new("ShaderNodeValToRGB")
    ao_ramp.color_ramp.elements[0].position = 0.24
    ao_ramp.color_ramp.elements[0].color = (1.0 - ao_darken, 1.0 - ao_darken, 1.0 - ao_darken, 1.0)
    ao_ramp.color_ramp.elements[1].position = 0.90
    ao_ramp.color_ramp.elements[1].color = (1.0, 1.0, 1.0, 1.0)
    nt.links.new(ao_node.outputs["AO"], ao_ramp.inputs["Fac"])

    ao_mul = nt.nodes.new("ShaderNodeMix")
    ao_mul.data_type = "RGBA"
    ao_mul.blend_type = "MULTIPLY"
    ao_mul.inputs["Factor"].default_value = 0.92
    nt.links.new(color_socket, ao_mul.inputs["A"])
    nt.links.new(ao_ramp.outputs["Color"], ao_mul.inputs["B"])

    # 2b. Darken recessed height grooves in albedo too (classic AAA panel-line cavity shading!)
    height_tex_sock = None
    if height_path is not None and height_path.exists():
        h_img = bpy.data.images.load(str(height_path), check_existing=True)
        h_img.colorspace_settings.name = "Non-Color"
        h_tex = nt.nodes.new("ShaderNodeTexImage")
        h_tex.image = h_img
        h_tex.projection = "BOX"
        h_tex.projection_blend = 0.12
        nt.links.new(mapping.outputs["Vector"], h_tex.inputs["Vector"])
        height_tex_sock = h_tex.outputs["Color"]

        h_cavity = nt.nodes.new("ShaderNodeMapRange")
        h_cavity.inputs["From Min"].default_value = 0.05
        h_cavity.inputs["From Max"].default_value = 0.65
        h_cavity.inputs["To Min"].default_value = 0.42
        h_cavity.inputs["To Max"].default_value = 1.05
        nt.links.new(height_tex_sock, h_cavity.inputs["Value"])

        cav_mul = nt.nodes.new("ShaderNodeMix")
        cav_mul.data_type = "RGBA"
        cav_mul.blend_type = "MULTIPLY"
        cav_mul.inputs["Factor"].default_value = 0.78
        nt.links.new(ao_mul.outputs["Result"], cav_mul.inputs["A"])
        nt.links.new(h_cavity.outputs["Result"], cav_mul.inputs["B"])
        pre_wear_color = cav_mul.outputs["Result"]
    else:
        pre_wear_color = ao_mul.outputs["Result"]

    # 3. Geometry Pointiness + Fine Noise -> Crisp Chipped Bare-Titanium Edge Wear!
    geom = nt.nodes.new("ShaderNodeNewGeometry")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 24.0
    noise.inputs["Detail"].default_value = 10.0
    noise.inputs["Roughness"].default_value = 0.68
    nt.links.new(tex_coord.outputs["Object"], noise.inputs["Vector"])

    edge_ramp = nt.nodes.new("ShaderNodeValToRGB")
    edge_ramp.color_ramp.elements[0].position = 0.512
    edge_ramp.color_ramp.elements[0].color = (0.0, 0.0, 0.0, 1.0)
    edge_ramp.color_ramp.elements[1].position = 0.562
    edge_ramp.color_ramp.elements[1].color = (edge_wear, edge_wear, edge_wear, 1.0)
    nt.links.new(geom.outputs["Pointiness"], edge_ramp.inputs["Fac"])

    wear_mix = nt.nodes.new("ShaderNodeMix")
    wear_mix.data_type = "RGBA"
    wear_mix.blend_type = "MIX"
    wear_mix.inputs["B"].default_value = (0.76, 0.80, 0.85, 1.0)  # bare chipped titanium edge
    nt.links.new(edge_ramp.outputs["Color"], wear_mix.inputs["Factor"])
    nt.links.new(pre_wear_color, wear_mix.inputs["A"])
    nt.links.new(wear_mix.outputs["Result"], bsdf.inputs["Base Color"])

    # 4. Micro-Roughness variation (grime/cavities rough, bare plates sleek!)
    r_math = nt.nodes.new("ShaderNodeMapRange")
    r_math.inputs["From Min"].default_value = 0.0
    r_math.inputs["From Max"].default_value = 1.0
    r_math.inputs["To Min"].default_value = max(0.14, roughness - 0.16)
    r_math.inputs["To Max"].default_value = min(0.92, roughness + 0.26)
    nt.links.new(noise.outputs["Fac"], r_math.inputs["Value"])
    nt.links.new(r_math.outputs["Result"], bsdf.inputs["Roughness"])
    bsdf.inputs["Metallic"].default_value = metallic

    # 5. Nano Banana Height Map -> High-Definition Tangent Normal Bump!
    if height_tex_sock is not None:
        bump = nt.nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = min(1.0, bump_strength)
        bump.inputs["Distance"].default_value = 0.048
        nt.links.new(height_tex_sock, bump.inputs["Height"])
        nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])

    return mat


def smart_uv_and_bake_pbr(
    objects: list,
    out_dir: Path,
    tex_size: int = 1024,
    glb_name: str = "model.glb",
) -> dict[str, Path]:
    """Apply modifiers, smooth normals, pack a single clean UV atlas across all objects,
    bake 4 PBR maps (albedo, normal, orm, emissive) via Cycles, and export GLB.

    Coordinate convention: Blender (+X nose, +Z up, +Y left) -> glTF export converts to (+X nose, +Y up, -Z left)
    automatically via glTF exporter's Y-up transform!
    """
    import bpy

    out_dir.mkdir(parents=True, exist_ok=True)
    # 1. Apply modifiers & smooth normals on every mesh object
    for obj in objects:
        apply_all_modifiers(obj)
        set_smooth_normals(obj, 36.0)

    # 1b. Join into at most 2 clean meshes (`hull_body` + `turret_body`) so Cycles
    #     bakes 2 objects instead of 300 (100x faster!) while preserving hull/turret split!
    turret_tokens = ("turret", "cannon", "railgun", "barrel", "mantlet", "shield", "vls", "optic", "mast", "bustle")
    hull_objs = [o for o in objects if not any(tok in o.name.lower() for tok in turret_tokens)]
    turret_objs = [o for o in objects if any(tok in o.name.lower() for tok in turret_tokens)]

    def _join_group(group: list, merged_name: str):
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
        return merged

    merged_objs = []
    h_merged = _join_group(hull_objs, "hull_body")
    if h_merged is not None:
        merged_objs.append(h_merged)
    t_merged = _join_group(turret_objs, "turret_body")
    if t_merged is not None:
        merged_objs.append(t_merged)
    objects = merged_objs
    print(f"[aaa_blender_kit] Merged into {len(objects)} bake groups: {[o.name for o in objects]}", flush=True)

    # 2. Multi-object Smart UV Project into ONE shared 0..1 texture atlas!
    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.smart_project(angle_limit=math.radians(66.0), island_margin=0.003, scale_to_bounds=False)
    bpy.ops.object.mode_set(mode="OBJECT")

    # 3. Create bake target images and wire an active Image Texture node into EVERY material
    def make_target(name: str, srgb: bool) -> object:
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
    scene.render.bake.margin = 6
    scene.render.bake.use_clear = True

    # Helper: bake a Principled BSDF channel cleanly via temporary Emission hook (instant, noise-free, 100% exact!)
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
    bake_channel_via_emit(img_albedo, "Base Color", (0.5, 0.5, 0.5, 1.0))

    print(f"[aaa_blender_kit] Baking {tex_size}x{tex_size} Roughness...", flush=True)
    bake_channel_via_emit(img_rough, "Roughness", (0.5, 0.5, 0.5, 1.0))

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
    activate_target(img_ao)
    scene.cycles.samples = 24
    bpy.ops.object.bake(type="AO")

    # Remove temporary bake target nodes before GLB export
    for nt, bn in bake_nodes:
        nt.nodes.remove(bn)

    # Save PNGs + pack ORM (R=AO, G=Roughness, B=Metallic)
    p_albedo = out_dir / "albedo.png"
    p_normal = out_dir / "normal.png"
    p_orm = out_dir / "orm.png"
    p_emissive = out_dir / "emissive.png"

    def save_img(b_img, path: Path) -> np.ndarray:
        b_img.filepath_raw = str(path)
        b_img.file_format = "PNG"
        b_img.save()
        return np.asarray(Image.open(path).convert("RGBA"), dtype=np.uint8)

    save_img(img_albedo, p_albedo)
    save_img(img_normal, p_normal)
    save_img(img_emissive, p_emissive)
    ao_arr = save_img(img_ao, out_dir / "_tmp_ao.png")
    r_arr = save_img(img_rough, out_dir / "_tmp_rough.png")
    m_arr = save_img(img_metal, out_dir / "_tmp_metal.png")

    orm_rgb = np.stack([ao_arr[..., 0], r_arr[..., 0], m_arr[..., 0]], axis=-1)
    Image.fromarray(orm_rgb, mode="RGB").save(p_orm)
    for tmp in ("_tmp_ao.png", "_tmp_rough.png", "_tmp_metal.png"):
        (out_dir / tmp).unlink(missing_ok=True)

    # Export clean GLB (with UV0 + smooth normals + node names preserved for hull/turret tagging!)
    p_glb = out_dir / glb_name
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
