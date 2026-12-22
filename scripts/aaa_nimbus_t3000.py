"""Build T-3000 "NIMBUS" — Experimental Droplet-Siege Tank (AAA PBR VXM2 Showcase).

Faithful organic Catmull-Clark Subsurf + precision mechanical reconstruction of `01_nimbus.jpg`:
- Clean horizontal turret bearing plane at `Z_SPLIT = 1.82` (0 hull/turret cross-bleed)
- Calibrated satin liquid-titanium silver-blue metamaterial palette (`sRGB -> Linear` exact,
  zero negative `BrightContrast` dark-navy corruption!)
- Quad fluidic mag-lev pods with crescent-arch Subsurf upper cowls (leaving lower tracks & 7 discrete
  glowing cyan mag-lev stator pads cleanly visible!), glowing cyan aero leading-edge splitter lips,
  sculpted outer flank hub blisters, and twin-ribbed articulated swing-arms
- Compound-curved Manta-droplet central hull carapace with surface-fitted cyan contour strips,
  streamlined upper glacis sensor blisters, recessed lower intake louvers, Boolean-carved flank
  Nanite Drone Launch Bays (with docked quad-drone), and rear twin Quantum Fusion thruster nacelles
- Swept stingray-droplet turret carapace tapering to a sharp aerodynamic tail spine, with surface-fitted
  cheek quantum grooves, 4-slat glowing rear cheek radiator gills, 3 flush circular VLS missile silos
  per side with pointed warheads, true Goldberg hexagonal geodesic Quantum Forcefield Dome, and
  faired teardrop mantlet + pre-accelerator coil chamber + 4-ring 550mm Quantum Railgun.

Usage:
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/aaa_nimbus_t3000.py [--tex-size 1024|2048|4096]
"""
from __future__ import annotations

import argparse
import math
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

import aaa_blender_kit as kit  # noqa: E402
from aaa_recipe import Finish

TEX_DIR = Path("D:/rts-vox-aaa-20261219/textures")
OUT_ROOT = Path("D:/rts-vox-aaa-20261219/nimbus")
Z_SPLIT = 1.82  # Exact hull (< 1.82) / rotating turret (>= 1.82) bearing plane in Blender Z (GLB Y)


def _crescent_arch_ring_x(
    x: float,
    cy: float,
    z_base: float,
    z_crown: float,
    hw_outer: float,
    hw_inner: float,
    arch_lift: float,
) -> list[tuple[float, float, float]]:
    """12-point inverted-U crescent fender cross-section wrapping OVER the track without hiding lower wheels/stators."""
    z_mid = 0.5 * (z_base + z_crown)
    z_under = z_base + arch_lift
    return [
        (x, cy - hw_outer, z_base),
        (x, cy - hw_outer * 1.03, z_mid),
        (x, cy - hw_outer * 0.76, z_crown * 0.94 + z_base * 0.06),
        (x, cy, z_crown),
        (x, cy + hw_outer * 0.76, z_crown * 0.94 + z_base * 0.06),
        (x, cy + hw_outer * 1.03, z_mid),
        (x, cy + hw_outer, z_base),
        (x, cy + hw_inner, z_base + 0.04),
        (x, cy + hw_inner * 0.85, z_under * 0.85 + z_crown * 0.15),
        (x, cy, z_under * 0.65 + z_crown * 0.35),
        (x, cy - hw_inner * 0.85, z_under * 0.85 + z_crown * 0.15),
        (x, cy - hw_inner, z_base + 0.04),
    ]


def _droplet_ring_z(
    z: float,
    cx: float,
    rx_fwd: float,
    rx_aft: float,
    ry: float,
    tail_pinch: float = 0.78,
    segs: int = 28,
) -> list[tuple[float, float, float]]:
    """Smooth aerodynamic Manta/stingray droplet horizontal cross-section (wide rounded front, sharp swept tail)."""
    ring = []
    for i in range(segs):
        ang = 2.0 * math.pi * i / segs
        ca = math.cos(ang)
        sa = math.sin(ang)
        if ca >= 0.0:
            # Slightly fuller rounded nose shoulders
            x = cx + rx_fwd * (ca ** 0.92)
            y = ry * sa * (0.94 + 0.06 * (1.0 - ca))
        else:
            t = -ca  # 0..1 toward tail
            x = cx - rx_aft * t
            pinch = max(0.08, 1.0 - tail_pinch * (t ** 1.55))
            y = ry * sa * pinch
        ring.append((x, y, z))
    return ring


def _inlay(shell, name, mat, path, width, lift, side=0.0):
    """Sweep a single tapered strip over the evaluated shell, including both edges."""
    import bpy
    from mathutils import Vector

    kit.apply_all_modifiers(shell)
    bpy.context.view_layer.update()
    rings = []
    direction = Vector((0, -side, 0) if side else (0, 0, -1))
    for k in range(25):
        t = k / 24
        x, y = path(t)
        half = width * (0.18 + 0.82 * math.sin(math.pi * t) ** 0.55) * 0.5
        row = []
        for offset in (-half, 0, half):
            start = (x, side * 4, y + offset) if side else (x, y + offset, 4)
            hit, point, _, _ = shell.ray_cast(start, direction)
            if not hit:
                raise ValueError(f"{name} misses shell at {start}")
            row.append(point)
        rings.append([tuple(v - lift * direction) for v in row] +
                     [tuple(v + .018 * direction) for v in reversed(row)])
    strip = kit.make_loft(name, rings, mat=mat)
    if "team" in mat.name:
        # Measure across the swept strip before the hull/turret join. Both
        # skins of each six-vertex section share the same centre line.
        field = strip.data.attributes.new("iff_center", "FLOAT", "POINT")
        for vertex in strip.data.vertices:
            field.data[vertex.index].value = float(vertex.index % 6 in (1, 4))
    strip["smooth_angle"] = 48.0
    return strip


def _oriented_torus_ring(name, center, normal, major_r, minor_r, major_seg=24, minor_seg=8, mat=None):
    """Closed torus ring oriented perpendicular to an arbitrary 3D surface normal."""
    import bmesh
    from mathutils import Vector

    n = Vector(normal).normalized()
    ref = Vector((0.0, 0.0, 1.0)) if abs(n.z) < 0.9 else Vector((1.0, 0.0, 0.0))
    u = n.cross(ref).normalized()
    v = n.cross(u).normalized()
    c = Vector(center)
    bm = bmesh.new()
    ring_verts = []
    for i in range(major_seg):
        th = math.tau * i / major_seg
        radial = u * math.cos(th) + v * math.sin(th)
        rv = []
        for j in range(minor_seg):
            ph = math.tau * j / minor_seg
            pt = c + radial * (major_r + minor_r * math.cos(ph)) + n * (minor_r * math.sin(ph))
            rv.append(bm.verts.new((pt.x, pt.y, pt.z)))
        ring_verts.append(rv)
    for i in range(major_seg):
        a = ring_verts[i]
        b = ring_verts[(i + 1) % major_seg]
        for j in range(minor_seg):
            j2 = (j + 1) % minor_seg
            bm.faces.new((a[j], b[j], b[j2], a[j2]))
    obj = kit.create_mesh_object(name, bm, mat)
    obj["smooth_angle"] = 52.0
    return obj


def _service_hatch(shell, name, mats, objs, x, y, length, width, sweep):
    """Fit a shallow tapered hatch and one countersunk lock along the local skin normal."""
    def hit(u, v):
        ok, p, n, _ = shell.ray_cast((x+u, y+v, 4), (0,0,-1))
        if not ok or n.z < .45:
            raise ValueError(f"{name} outside dorsal shell")
        return p, n.normalized()

    center, axis = hit(0, 0)
    def surface(u, v, h):
        p, n = hit(u, v)
        return p + n * (.009 + h)

    edge, socket = [], []
    for i in range(64):
        angle = math.tau*i/64
        a, b = math.cos(angle), math.sin(angle)
        edge.append((length*a, width*b*(1-.23*a) + sweep*a))
        socket.append((.0126*a, .0126*b))
    cap = kit.armor_panel(name, surface, edge, mats["carapace_silver"],
                          depth=.014, bevel=.002, socket=socket)
    cap["smooth_angle"] = 46.
    objs.append(cap)
    # The .55-radius socket lip ends just below the surrounding skin along local normal.
    objs.extend(kit.socket_bolt(name+"_flush", center+axis*.002, axis,
                mats["carapace_slate"], mats["graphite_mech"], radius=.010))


def build_fluidic_pod(prefix: str, cx: float, cy: float, is_front: bool, mats: dict, objs: list) -> None:
    """Build one sculpted fluidic mag-lev pod (crescent cowl + aero splitter + flank blister + lower track/stators)."""
    side = 1.0 if cy >= 0.0 else -1.0
    half_len = 1.54
    half_w = 0.52

    # 1. Lower sculpted dark track loop (`z = 0.03..0.68`) visible underneath the fluidic fender arch!
    track_pts_xz = [
        (cx - half_len + 0.42, 0.03),
        (cx + half_len - 0.42, 0.03),
        (cx + half_len - 0.06, 0.32),
        (cx + half_len - 0.24, 0.66),
        (cx - half_len + 0.24, 0.66),
        (cx - half_len + 0.06, 0.32),
    ]
    objs.append(
        kit.make_prism_y(
            f"{prefix}_track_belt",
            track_pts_xz,
            cy - half_w * 0.84,
            cy + half_w * 0.84,
            mat=mats["track_rubber"],
            bevel=0.022,
        )
    )
    # Recessed dark graphite stator frame + drive drums inside track loop
    objs.append(
        kit.make_box(
            f"{prefix}_stator_frame",
            (cx - 0.98, cy - half_w * 0.90, 0.16),
            (cx + 0.98, cy + half_w * 0.90, 0.46),
            mat=mats["graphite_mech"],
            bevel=0.016,
        )
    )
    for idx_d, dx_d in enumerate((-0.96, -0.32, 0.32, 0.96)):
        objs.append(
            kit.make_lathe(
                f"{prefix}_roller_{idx_d}",
                [(-half_w * 0.93, 0.17), (half_w * 0.93, 0.17)],
                axis_origin=(cx + dx_d, cy, 0.28),
                axis="Y",
                segments=16,
                mat=mats["graphite_mech"],
            )
        )

    # Individual matte rubber tread shoes + 7 discrete glowing cyan mag-lev stator pads along lower track!
    for i in range(8):
        tx = cx - 1.00 + 2.00 * i / 7.0
        objs.append(
            kit.make_box(
                f"{prefix}_tread_pad_{i}",
                (tx - 0.08, cy - half_w * 0.88, 0.00),
                (tx + 0.08, cy + half_w * 0.88, 0.055),
                mat=mats["track_rubber"],
                bevel=0.010,
            )
        )
    for i in range(7):
        tx = cx - 0.90 + 1.80 * i / 6.0
        objs.append(
            kit.make_box(
                f"{prefix}_maglev_stator_{i}",
                (tx - 0.085, cy - half_w * 0.92, 0.09),
                (tx + 0.085, cy + half_w * 0.92, 0.165),
                mat=mats["cyan_core" if i % 2 == 1 else "cyan_deep"],
                bevel=0.006,
            )
        )
    # Curved front/rear lower mag-lev stator pads
    for sx in (-1.0, 1.0):
        for k, (ox, oz) in enumerate(((1.12, 0.16), (1.28, 0.28))):
            p_pad = kit.make_oriented_box(
                f"{prefix}_maglev_end_{int(sx+1)}_{k}",
                (cx + sx * (ox - 0.06), cy, oz - 0.03),
                (cx + sx * (ox + 0.06), cy, oz + 0.04),
                width=half_w * 1.82,
                height=0.048,
                mat=mats["cyan_deep"],
                bevel=0.006,
                up_hint=(-sx * 0.65, 0.0, 0.75),
            )
            if p_pad:
                objs.append(p_pad)

    # 2. Sleek Crescent-Arch Fluidic Fender Cowl (`Subsurf = 2`) with deeper arch reveal + exposed mechanical hub!
    cowl_rings = [
        _crescent_arch_ring_x(cx - half_len - 0.06, cy, 0.44, 0.76, half_w * 0.66, half_w * 0.46, 0.18),
        _crescent_arch_ring_x(cx - half_len + 0.34, cy, 0.44, 1.14, half_w * 1.08, half_w * 0.80, 0.44),
        _crescent_arch_ring_x(cx - 0.15, cy, 0.48, 1.28, half_w * 1.16, half_w * 0.84, 0.56),
        _crescent_arch_ring_x(cx + 0.42, cy, 0.46, 1.22, half_w * 1.14, half_w * 0.82, 0.52),
        _crescent_arch_ring_x(cx + half_len - 0.26, cy, 0.38, 0.98, half_w * 1.00, half_w * 0.74, 0.34),
        _crescent_arch_ring_x(cx + half_len + 0.14, cy, 0.32, 0.56, half_w * 0.68, half_w * 0.48, 0.12),
    ]
    cowl_obj = kit.make_loft(f"{prefix}_fluidic_cowl", cowl_rings, mat=mats["pod_shell"], subsurf=2)

    objs.append(cowl_obj)
    crown = lambda t: (cx - 1.08 + 2.12 * t, cy + side * (.08 + .08 * math.sin(math.pi * t)))
    objs.append(_inlay(cowl_obj, f"{prefix}_channel", mats["graphite_mech"], crown, .097, .012))
    objs.append(_inlay(cowl_obj, f"{prefix}_glow", mats["filament"], crown, .038, .022))
    objs.append(_inlay(cowl_obj, f"{prefix}_team_band", mats["carapace_team"],
                       lambda t: (cx - .92 + 1.66 * t, cy + side * (.30 + .091 * math.sin(math.pi * t))),
                       .18, .018))

    _service_hatch(cowl_obj, prefix+"_hatch", mats, objs,
                   cx-.23, cy-side*.106, .353, .112, side*.027)

    # 3. Signature Glowing Cyan Aero Leading-Edge Splitter Lip wrapping pod nose (`01_nimbus.jpg`!)
    lip_pts = [
        (cx + half_len - 0.24, cy - half_w * 0.84),
        (cx + half_len + 0.16, cy - half_w * 0.54),
        (cx + half_len + 0.26, cy),
        (cx + half_len + 0.16, cy + half_w * 0.54),
        (cx + half_len - 0.24, cy + half_w * 0.84),
    ]
    objs.append(
        kit.make_prism_z(
            f"{prefix}_aero_splitter_base",
            lip_pts,
            0.30,
            0.41,
            top_inset=0.10,
            mat=mats["carapace_slate"],
            bevel=0.016,
        )
    )
    objs.append(
        kit.make_prism_z(
            f"{prefix}_aero_splitter_glow",
            [
                (cx + half_len - 0.14, cy - half_w * 0.74),
                (cx + half_len + 0.20, cy - half_w * 0.48),
                (cx + half_len + 0.30, cy),
                (cx + half_len + 0.20, cy + half_w * 0.48),
                (cx + half_len - 0.14, cy + half_w * 0.74),
            ],
            0.325,
            0.385,
            top_inset=0.06,
            mat=mats["cyan_core"],
            bevel=0.008,
        )
    )

    # 4. Sculpted Deep Arch Mechanical Hub + Stepped Drive Rotor + Crisp Cyan Arch Contour (`01_nimbus.jpg`!)
    by_in = cy + side * (half_w * 0.90)
    by_out = cy + side * (half_w * 1.18)
    # Recessed dark carbon-composite wheel-arch bezel framing the exposed mechanical drive hub
    objs.append(
        kit.make_lathe(
            f"{prefix}_arch_hub_housing",
            [
                (min(by_in, by_out - side * 0.04), 0.36),
                (max(by_in, by_out - side * 0.04), 0.34),
            ],
            axis_origin=(cx, 0.0, 0.56),
            axis="Y",
            segments=24,
            mat=mats["graphite_mech"],
        )
    )
    # Machined titanium central drive hub rotor + optical sensor center cap
    objs.append(
        kit.make_lathe(
            f"{prefix}_arch_hub_rotor",
            [
                (min(by_in + side * 0.04, by_out + side * 0.03), 0.22),
                (max(by_in + side * 0.04, by_out + side * 0.03), 0.16),
            ],
            axis_origin=(cx, 0.0, 0.56),
            axis="Y",
            segments=20,
            mat=mats["steel_machined"],
        )
    )
    objs.append(
        kit.make_torus_ring(
            f"{prefix}_arch_hub_glow",
            (cx, by_out - side * 0.02, 0.56),
            0.27,
            0.022,
            axis="Y",
            major_seg=24,
            minor_seg=8,
            mat=mats["filament"],
        )
    )
    # Sleek flanking dark anodized aero fairings fore/aft of the mechanical hub
    for sx_f, (xa, xb) in enumerate(((-0.98, -0.34), (0.34, 0.98))):
        objs.append(
            kit.make_box(
                f"{prefix}_flank_fairing_{sx_f}",
                (cx + xa, min(by_in, by_out - side * 0.03), 0.50),
                (cx + xb, max(by_in, by_out - side * 0.03), 0.78),
                mat=mats["carapace_slate"],
                bevel=0.022,
            )
        )
    # Crisp glowing cyan lower arch contour bar framing the track well
    objs.append(
        kit.make_box(
            f"{prefix}_arch_contour_glow",
            (cx - 0.88, min(by_in + side * 0.04, by_out - side * 0.01), 0.45),
            (cx + 0.88, max(by_in + side * 0.04, by_out - side * 0.01), 0.50),
            mat=mats["cyan_deep"],
            bevel=0.006,
        )
    )

    # 5. Articulated Streamlined Swing-Arm Struts linking pod to central droplet hull
    hx = 0.98 if is_front else -1.08
    hy_hull = side * 1.32
    hy_pod = cy - side * (half_w * 0.92)
    objs.append(
        kit.make_lathe(
            f"{prefix}_hull_socket",
            [(-0.26, 0.22), (0.26, 0.22)],
            axis_origin=(hx, hy_hull, 0.88),
            axis="X",
            segments=16,
            mat=mats["graphite_mech"],
        )
    )
    arm_main = kit.make_oriented_box(
        f"{prefix}_swing_arm",
        (hx, hy_hull, 0.88),
        (cx - (0.18 if is_front else -0.18), hy_pod, 0.76),
        width=0.38,
        height=0.22,
        mat=mats["graphite_mech"],
        bevel=0.022,
    )
    if arm_main:
        objs.append(arm_main)
    arm_glow = kit.make_oriented_box(
        f"{prefix}_swing_conduit",
        (hx, hy_hull, 0.99),
        (cx - (0.18 if is_front else -0.18), hy_pod, 0.87),
        width=0.07,
        height=0.045,
        mat=mats["cyan_deep"],
        bevel=0.006,
    )
    if arm_glow:
        objs.append(arm_glow)


def build_nimbus(tex_size: int = 1024, run_compile: bool = True, *, out=None, textures=None, **options) -> dict:
    kit.reset_scene()
    output, tiles = out or OUT_ROOT, textures or TEX_DIR

    albedo_track = tiles / "track_tread_albedo.jpg"
    reg_cache = output / "baked" / "_reg_cache"
    shell = Finish(grain=.12, scratches=True, rolled=.035, oxide=.09, seed=613)

    mats = {
        # High-sheen satin liquid-titanium carapace (radically sleeker & more metallic than Behemoth's battle steel!)
        "carapace_silver": kit.make_pbr_material(
            "carapace_silver",
            finish=shell,
            reg_cache_dir=reg_cache,
            base_srgb=(0.681, 0.70, 0.735),
            metallic=0.84,
            roughness=0.22,
            tex_scale=0.38,
            albedo_contrast=0.62,
            texture_blend=0.56,
            edge_wear=0.048,
            edge_srgb=(0.86, 0.90, 0.96),
            cavity_darken=0.34,
            bump_strength=0.42,
            bump_distance=0.010,
        ),
        # Darker anodized aerospace titanium for dorsal spine, secondary shells & turret trim
        "carapace_slate": kit.make_pbr_material(
            "carapace_slate",
            finish=shell,
            reg_cache_dir=reg_cache,
            base_srgb=(0.30, 0.36, 0.45),
            metallic=0.76,
            roughness=0.28,
            tex_scale=0.44,
            albedo_contrast=0.58,
            texture_blend=0.68,
            edge_wear=0.035,
            edge_srgb=(0.70, 0.76, 0.84),
            cavity_darken=0.36,
            bump_strength=0.40,
            bump_distance=0.010,
        ),
        # Matte dark carbon-composite in shoulder cutouts, bays & mechanical frames (high contrast vs liquid titanium!)
        "graphite_mech": kit.make_pbr_material(
            "graphite_mech",
            finish=Finish(lathe_pitch_m=.075),
            reg_cache_dir=reg_cache,
            base_srgb=(0.09, 0.11, 0.14),
            metallic=0.14,
            roughness=0.68,
            tex_scale=0.58,
            albedo_contrast=0.50,
            texture_blend=0.52,
            edge_wear=0.016,
            cavity_darken=0.32,
            bump_strength=0.34,
        ),
        # Glossy dark optical glass for recessed sensor blisters & visor slits
        "optic_glass": kit.make_pbr_material(
            "optic_glass",
            base_srgb=(0.04, 0.09, 0.16),
            metallic=0.12,
            roughness=0.08,
            edge_wear=0.0,
            bump_strength=0.0,
        ),
        "steel_machined": kit.make_pbr_material(
            "steel_machined",
            reg_cache_dir=reg_cache,
            base_srgb=(0.72, 0.77, 0.83),
            metallic=0.94,
            roughness=0.18,
            tex_scale=0.60,
            albedo_contrast=0.44,
            texture_blend=0.52,
            edge_wear=0.08,
            cavity_darken=0.20,
            bump_strength=0.24,
        ),
        "track_rubber": kit.make_pbr_material(
            "track_rubber",
            albedo_path=albedo_track,
            reg_cache_dir=reg_cache,
            base_srgb=(0.10, 0.11, 0.12),
            metallic=0.02,
            roughness=0.88,
            tex_scale=1.15,
            albedo_contrast=0.62,
            texture_blend=0.70,
            edge_wear=0.03,
            cavity_darken=0.36,
            bump_strength=0.54,
            bump_distance=0.014,
        ),
        "cyan_deep": kit.make_pbr_material(
            "cyan_deep",
            emissive_srgb=(0.0, 0.44, 1.0),
            emissive_strength=0.54,
        ),
        "cyan_core": kit.make_pbr_material(
            "cyan_core",
            emissive_srgb=(0.04, 0.80, 1.0),
            emissive_strength=1.0,
        ),
        "shield_pane": kit.make_pbr_material(
            "shield_pane",
            emissive_srgb=(0.0, 0.30, 0.90),
            emissive_strength=0.72,
        ),
    }
    mats["carapace_team"] = kit.aaa_materials.team_paint(
        mats["carapace_silver"], "carapace_team", metallic_scale=.025, undercoat=.96)
    # Satin insulating enamel over neutral primer, independent of silver reflections.
    paint = mats["carapace_team"].node_tree
    rough = paint.nodes["PanelRoughness"].inputs["A"]
    for link in list(rough.links):
        paint.links.remove(link)
    rough.default_value = .51
    # Graphite keyline at the rim of the team stripe.
    center = paint.nodes.new("ShaderNodeAttribute")
    center.attribute_name = "iff_center"
    rim = paint.nodes.new("ShaderNodeMapRange")
    rim.interpolation_type = "SMOOTHSTEP"
    rim.inputs["From Min"].default_value = .10
    rim.inputs["From Max"].default_value = .22
    rim.inputs["To Min"].default_value = .035
    paint.links.new(center.outputs["Fac"], rim.inputs["Value"])
    primer = paint.nodes.new("ShaderNodeMixRGB")
    primer.inputs[1].default_value = (.018, .018, .018, 1.)
    paint.links.new(rim.outputs[0], primer.inputs[0])
    paint.links.new(paint.nodes["PanelPigment"].outputs[0], primer.inputs[2])
    paint.links.new(primer.outputs[0], paint.nodes["LinearGrain"].inputs[1])
    # Shade the lower crescent continuously, preserving its smooth normals.
    pod = mats["pod_shell"] = mats["carapace_silver"].copy()
    pod.name = "smoked_titanium"
    tree = pod.node_tree
    z = tree.nodes.new("ShaderNodeSeparateXYZ")
    tree.links.new(tree.nodes.new("ShaderNodeNewGeometry").outputs["Position"], z.inputs[0])
    fade = tree.nodes.new("ShaderNodeMapRange")
    fade.interpolation_type = "SMOOTHSTEP"
    for key, value in [("From Min", .50), ("From Max", .87), ("To Min", .095), ("To Max", 1.)]:
        fade.inputs[key].default_value = value
    tree.links.new(z.outputs["Z"], fade.inputs["Value"])
    shade = tree.nodes.new("ShaderNodeMixRGB")
    shade.blend_type = "MULTIPLY"
    shade.inputs[0].default_value = 1.
    base = tree.nodes["LinearGrain"].inputs[1]
    tree.links.new(base.links[0].from_socket, shade.inputs[1])
    tree.links.new(fade.outputs[0], shade.inputs[2])
    tree.links.new(shade.outputs[0], base)
    mats["filament"] = kit.make_pbr_material(
        "filament", emissive_srgb=(.025, .74, 1.), emissive_strength=.24)

    objs: list = []

    # =========================================================================
    # 1. QUAD FLUIDIC MAG-LEV PODS (Z <= 1.28 < Z_SPLIT)
    # =========================================================================
    for name, px, py, is_f in (
        ("hull_pod_fl", 1.94, 2.24, True),
        ("hull_pod_fr", 1.94, -2.24, True),
        ("hull_pod_rl", -2.12, 2.20, False),
        ("hull_pod_rr", -2.12, -2.20, False),
    ):
        build_fluidic_pod(name, px, py, is_f, mats, objs)

    # =========================================================================
    # 2. COMPOUND-CURVED MANTA-DROPLET HULL CARAPACE (STRICTLY Z <= 1.815)
    # =========================================================================
    hull_rings = [
        _droplet_ring_z(0.50, 0.08, 2.35, 2.95, 1.18, tail_pinch=0.76),
        _droplet_ring_z(0.88, 0.12, 3.05, 3.55, 1.66, tail_pinch=0.74),
        _droplet_ring_z(1.32, 0.00, 2.68, 3.45, 1.62, tail_pinch=0.76),
        _droplet_ring_z(1.62, -0.14, 1.92, 2.85, 1.28, tail_pinch=0.78),
        _droplet_ring_z(1.79, -0.22, 1.30, 2.05, 0.96, tail_pinch=0.80),
    ]
    hull_body = kit.make_loft("hull_droplet_carapace", hull_rings, mat=mats["carapace_silver"], subsurf=2)

    # Carve the drone bays before fitting the shoulder inlays.
    # Note: Catmull-Clark Subsurf pulls the nose cage inward by ~9%, so groove points hug the true subdivided surface!
    for sy in (-1.0, 1.0):
        # Swept almond-shaped Nanite Drone Bay recess (`x = -1.08..0.14, z = 0.98..1.44`)
        bay_cut = kit.make_prism_y(
            f"hull_drone_bay_cut_{int(sy+1)}",
            [
                (-1.08, 1.08),
                (-0.78, 0.98),
                (0.14, 1.02),
                (-0.10, 1.42),
                (-0.88, 1.40),
            ],
            min(sy * 1.14, sy * 1.72),
            max(sy * 1.14, sy * 1.72),
            mat=mats["graphite_mech"],
            bevel=0.015,
        )
        kit.boolean_cut(hull_body, bay_cut, delete_cutter=True)

    objs.append(hull_body)

    # Central sculpted dorsal armor spine + matte carbon shoulder cutouts (`01_nimbus.jpg`!)
    glacis_inset_rings = [
        _droplet_ring_z(1.42, 0.85, 1.44, 0.96, 0.72, tail_pinch=0.45, segs=20),
        _droplet_ring_z(1.63, 0.65, 1.14, 0.86, 0.56, tail_pinch=0.45, segs=20),
    ]
    objs.append(kit.make_loft("hull_glacis_panel", glacis_inset_rings, mat=mats["carapace_slate"], subsurf=1))

    # Central raised armored spine crest tapering down the droplet nose + optical glass nose slit
    objs.append(
        kit.make_prism_y(
            "hull_dorsal_spine_crest",
            [
                (0.55, 1.66),
                (1.75, 1.54),
                (2.74, 1.06),
                (2.60, 0.94),
                (1.62, 1.38),
                (0.55, 1.48),
            ],
            -0.24,
            0.24,
            end_inset=0.22,
            mat=mats["graphite_mech"],
            bevel=0.018,
        )
    )
    objs.append(
        kit.make_prism_y(
            "hull_nose_optic_glass",
            [(2.08, 1.38), (2.56, 1.14), (2.48, 1.08), (2.02, 1.32)],
            -0.16,
            0.16,
            end_inset=0.10,
            mat=mats["optic_glass"],
            bevel=0.008,
        )
    )

    for sy in (-1.0, 1.0):
        # Follow the subdivided shoulder instead of intersecting it with straight boxes.
        shoulder = lambda t: (2.65 - 1.95 * t, sy * (.32 + .89 * math.sin(1.38 * t)))
        objs.append(_inlay(hull_body, f"hull_shoulder_{sy}", mats["graphite_mech"], shoulder, .19, .016))
        objs.append(_inlay(hull_body, f"hull_seam_{sy}", mats["filament"], shoulder, .046, .032))

        _service_hatch(hull_body, "hull_service", mats, objs,
                       1.67, sy*.455, .266, .101, -sy*.062)

        # Upper glacis streamlined teardrop sensor blister + optical glass lens + glowing optic core
        sx_b, sy_b, sz_b = 1.48, sy * 0.84, 1.38
        objs.append(
            kit.make_lathe(
                f"hull_sensor_pod_{int(sy+1)}",
                [(-0.26, 0.06), (-0.08, 0.135), (0.16, 0.115), (0.24, 0.075)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=16,
                mat=mats["graphite_mech"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_sensor_glass_{int(sy+1)}",
                [(0.14, 0.085), (0.23, 0.068)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=14,
                mat=mats["optic_glass"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_sensor_eye_{int(sy+1)}",
                [(0.20, 0.052), (0.265, 0.042)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=14,
                mat=mats["cyan_core"],
            )
        )

        # Lower forward flank recessed louver vents (`x = 0.35..0.85, z = 0.72..0.90`)
        objs.append(
            kit.make_box(
                f"hull_intake_bezel_{int(sy+1)}",
                (0.32, min(sy * 1.40, sy * 1.54), 0.72),
                (0.86, max(sy * 1.40, sy * 1.54), 0.92),
                mat=mats["graphite_mech"],
                bevel=0.012,
            )
        )
        for lv in range(3):
            lz = 0.755 + lv * 0.052
            objs.append(
                kit.make_box(
                    f"hull_intake_slat_{int(sy+1)}_{lv}",
                    (0.40, min(sy * 1.46, sy * 1.555), lz),
                    (0.78, max(sy * 1.46, sy * 1.555), lz + 0.022),
                    mat=mats["cyan_deep"],
                    bevel=0.003,
                )
            )

        # Flank Nanite Drone Launch Bay interior + docked sleek quad-rotor repair drone!
        objs.append(
            kit.make_box(
                f"hull_bay_back_{int(sy+1)}",
                (-0.92, min(sy * 1.15, sy * 1.22), 1.03),
                (-0.02, max(sy * 1.15, sy * 1.22), 1.37),
                mat=mats["cyan_deep"],
                bevel=0.006,
            )
        )
        objs.append(
            kit.make_box(
                f"hull_bay_core_{int(sy+1)}",
                (-0.78, min(sy * 1.20, sy * 1.25), 1.16),
                (-0.14, max(sy * 1.20, sy * 1.25), 1.24),
                mat=mats["cyan_core"],
                bevel=0.004,
            )
        )
        # Miniature streamlined Nanite Drone inside bay
        objs.append(
            kit.make_lathe(
                f"hull_drone_disc_{int(sy+1)}",
                [(1.15, 0.14), (1.22, 0.17), (1.27, 0.09)],
                axis_origin=(-0.45, sy * 1.38, 0.0),
                axis="Z",
                segments=14,
                mat=mats["steel_machined"],
            )
        )
        objs.append(
            kit.make_torus_ring(
                f"hull_drone_ring_{int(sy+1)}",
                (-0.45, sy * 1.38, 1.20),
                0.15,
                0.016,
                axis="Z",
                major_seg=16,
                minor_seg=6,
                mat=mats["cyan_core"],
            )
        )

    # Streamlined Tucked Rear Quantum Fusion Core Exhaust Cowls (`x = -3.18..-2.28`, hollowed with blazing open fusion cores!)
    for sy in (-1.0, 1.0):
        ey = sy * 0.40
        ez = 1.02
        nacelle = kit.make_lathe(
            f"hull_exhaust_nacelle_{int(sy+1)}",
            [(-3.16, 0.19), (-3.06, 0.225), (-2.68, 0.245), (-2.25, 0.20)],
            axis_origin=(0.0, ey, ez),
            axis="X",
            segments=22,
            mat=mats["graphite_mech"],
        )
        nac_cut = kit.make_lathe(
            f"hull_exhaust_cut_{int(sy+1)}",
            [(-3.24, 0.16), (-2.96, 0.145)],
            axis_origin=(0.0, ey, ez),
            axis="X",
            segments=18,
            mat=mats["graphite_mech"],
        )
        kit.boolean_cut(nacelle, nac_cut, delete_cutter=True)
        objs.append(nacelle)
        objs.append(
            kit.make_lathe(
                f"hull_exhaust_deep_{int(sy+1)}",
                [(-3.15, 0.152), (-2.98, 0.14)],
                axis_origin=(0.0, ey, ez),
                axis="X",
                segments=18,
                mat=mats["cyan_deep"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_exhaust_core_{int(sy+1)}",
                [(-3.18, 0.095), (-3.02, 0.11)],
                axis_origin=(0.0, ey, ez),
                axis="X",
                segments=16,
                mat=mats["cyan_core"],
            )
        )

    # =========================================================================
    # 2B. INTERNAL STRUCTURAL RIBS, REACTOR CORE & HULL BEARING WELL (Z <= 1.815)
    # =========================================================================
    for b_idx, bx in enumerate((-1.65, -0.45, 0.80)):
        objs.append(
            kit.make_box(
                f"hull_internal_bulkhead_{b_idx}",
                (bx - 0.07, -0.88, 0.62),
                (bx + 0.07, 0.88, 1.48),
                mat=mats["graphite_mech"],
                bevel=0.010,
            )
        )
    for sy_p in (-1.0, 1.0):
        c_pipe = kit.make_cylinder_between(
            f"hull_internal_conduit_{int(sy_p+1)}",
            (-2.35, sy_p * 0.36, 1.06),
            (0.65, sy_p * 0.36, 1.06),
            0.085,
            0.085,
            segments=10,
            mat=mats["steel_machined"],
        )
        if c_pipe:
            objs.append(c_pipe)
    objs.append(
        kit.make_lathe(
            "hull_internal_quantum_core",
            [(0.72, 0.40), (1.42, 0.40)],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=16,
            mat=mats["carapace_slate"],
        )
    )
    # Dark carbon-composite hull bearing well collar meeting turret neck ring cleanly
    objs.append(
        kit.make_lathe(
            "hull_turret_neck_well",
            [(1.68, 1.32), (1.76, 1.26), (1.815, 1.18)],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["graphite_mech"],
        )
    )

    # =========================================================================
    # 3. STINGRAY-DROPLET TURRET CARAPACE (STRICTLY Z >= Z_SPLIT + 0.005)
    # =========================================================================
    objs.append(
        kit.make_lathe(
            "turret_neck_ring",
            [
                (Z_SPLIT + 0.005, 1.18),
                (Z_SPLIT + 0.06, 1.22),
                (Z_SPLIT + 0.11, 1.15),
                (Z_SPLIT + 0.17, 1.26),
            ],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["graphite_mech"],
        )
    )

    # Compound-curved Stingray-Droplet Turret with uplifted swept tail fin (`x -> -3.22, z = 2.66`!)
    objs[-1]["lathe"] = True  # turret local origin is the centre of the neck
    t_rings = [
        _droplet_ring_z(1.94, 0.04, 1.38, 2.05, 1.34, tail_pinch=0.84),
        _droplet_ring_z(2.24, 0.02, 1.66, 2.85, 1.64, tail_pinch=0.82),
        [
            (x, y, 2.58 + (0.10 * max(0.0, (-x - 1.2) / 2.0)))
            for x, y, _ in _droplet_ring_z(2.58, -0.08, 1.36, 3.16, 1.32, tail_pinch=0.88)
        ],
        _droplet_ring_z(2.84, -0.22, 0.88, 2.15, 0.86, tail_pinch=0.86),
        _droplet_ring_z(2.96, -0.26, 0.52, 1.12, 0.54, tail_pinch=0.84),
    ]
    turret_shell = kit.make_loft("turret_stingray_carapace", t_rings, mat=mats["carapace_silver"], subsurf=2)

    # Evaluate the clean subdivided skin FIRST so VLS and gill fairings conform 100% to smooth normals
    # before boolean cuts are subtracted inside their openings!
    import bpy
    from mathutils import Vector

    kit.apply_all_modifiers(turret_shell)
    bpy.context.view_layer.update()

    vls_mounts = []
    gill_bezels = []
    vls_bezels = []
    for sy in (-1.0, 1.0):
        # Project a sleek rounded-aerospace fairing collar around the rear radiator gill pocket
        def _gill_hit(x_g, z_g):
            ok, pt, nm, _ = turret_shell.ray_cast((x_g, sy * 4.0, z_g), (0.0, -sy, 0.0))
            if not ok:
                return Vector((x_g, sy * 1.08, z_g)), Vector((0.0, sy, 0.0))
            return pt, nm.normalized()

        g_cx, g_cz = -1.27, 2.35
        g_dx, g_dz = -0.35, 0.05
        g_len = math.hypot(g_dx, g_dz)
        ux_g, uz_g = g_dx / g_len, g_dz / g_len
        vx_g, vz_g = -uz_g, ux_g

        def _gill_surface(u_l, v_l, h_l):
            wx = g_cx + u_l * ux_g + v_l * vx_g
            wz = g_cz + u_l * uz_g + v_l * vz_g
            pt, nm = _gill_hit(wx, wz)
            return pt + nm * (0.002 + h_l)

        g_outer, g_inner = [], []
        for i in range(48):
            th = math.tau * i / 48
            ca, sa = math.cos(th), math.sin(th)
            # Superellipse rounded-rect outline cleanly framing the boolean cut
            rx_s = abs(ca) ** 0.55 * (1.0 if ca >= 0 else -1.0)
            rz_s = abs(sa) ** 0.55 * (1.0 if sa >= 0 else -1.0)
            g_outer.append((0.365 * rx_s, 0.084 * rz_s))
            g_inner.append((0.328 * rx_s, 0.060 * rz_s))
        bezel_g = kit.armor_panel(
            f"turret_gill_bezel_{int(sy+1)}",
            _gill_surface,
            g_outer,
            mats["carapace_slate"],
            depth=0.022,
            bevel=0.003,
            socket=g_inner,
        )
        bezel_g["smooth_angle"] = 48.0
        gill_bezels.append(bezel_g)

        for m in range(3):
            mx = -0.10 - m * 0.31
            my = sy * (0.72 + m * 0.04)
            ok, p_hit, n_hit, _ = turret_shell.ray_cast((mx, my, 4.0), (0.0, 0.0, -1.0))
            if not ok:
                p_hit = Vector((mx, my, 2.74 - m * 0.04))
                n_hit = Vector((0.0, sy * 0.35, 0.936)).normalized()
            else:
                n_hit = n_hit.normalized()
            ref_v = Vector((1.0, 0.0, 0.0))
            t_v = n_hit.cross(ref_v).normalized()
            b_v = n_hit.cross(t_v).normalized()

            def _make_vls_surface(p0_v, n0_v, tv_v, bv_v):
                def _surf(u_c, v_c, h_c):
                    q = p0_v + tv_v * u_c + bv_v * v_c
                    ok_q, pq, nq, _ = turret_shell.ray_cast((q.x, q.y, 4.0), (0.0, 0.0, -1.0))
                    if ok_q:
                        return pq + nq.normalized() * (0.005 + h_c)
                    return q + n0_v * (0.005 + h_c)
                return _surf

            v_outer = [(0.124 * math.cos(math.tau * i / 40), 0.124 * math.sin(math.tau * i / 40)) for i in range(40)]
            v_inner = [(0.098 * math.cos(math.tau * i / 40), 0.098 * math.sin(math.tau * i / 40)) for i in range(40)]
            v_collar = kit.armor_panel(
                f"turret_vls_bezel_{int(sy+1)}_{m}",
                _make_vls_surface(p_hit, n_hit, t_v, b_v),
                v_outer,
                mats["carapace_slate"],
                depth=0.022,
                bevel=0.003,
                socket=v_inner,
            )
            v_collar["smooth_angle"] = 48.0
            vls_bezels.append(v_collar)
            vls_mounts.append((sy, m, p_hit, n_hit))

    # Carve rear radiator pockets and six 32-segment normal-aligned VLS wells inside the skin-fitted bezels!
    for sy in (-1.0, 1.0):
        gill_cut = kit.make_oriented_box(
            f"turret_gill_cut_{int(sy+1)}",
            (-0.94, sy * 1.24, 2.305),
            (-1.60, sy * 0.92, 2.395),
            width=0.28,
            height=0.155,
            mat=mats["graphite_mech"],
            bevel=0.012,
        )
        if gill_cut:
            kit.boolean_cut(turret_shell, gill_cut, delete_cutter=True)

    for sy, m, p_hit, n_hit in vls_mounts:
        silo_cut = kit.make_cylinder_between(
            f"turret_vls_cut_{int(sy+1)}_{m}",
            tuple(p_hit - n_hit * 0.16),
            tuple(p_hit + n_hit * 0.16),
            0.102,
            0.102,
            segments=32,
            mat=mats["graphite_mech"],
        )
        if silo_cut:
            kit.boolean_cut(turret_shell, silo_cut, delete_cutter=True)

    objs.append(turret_shell)
    objs.extend(gill_bezels)
    objs.extend(vls_bezels)

    # Populate recessed turret cheek filaments, glowing radiator gill slats & flush VLS missiles
    for sy in (-1.0, 1.0):
        cheek = lambda t: (1.29 - 2.05 * t, 2.19 + .18 * t)
        objs.append(_inlay(turret_shell, f"turret_channel_{sy}", mats["graphite_mech"], cheek, .105, .014, sy))
        objs.append(_inlay(turret_shell, f"turret_seam_{sy}", mats["filament"], cheek, .042, .027, sy))
        objs.append(_inlay(turret_shell, f"turret_team_{sy}", mats["carapace_team"],
                           lambda t: (1.08 - 1.89 * t, 2.35 + .145 * t), .175, .018, sy))

        _service_hatch(turret_shell, "turret_service", mats, objs,
                       -1.27, sy*.332, .328, .128, sy*.057)

        # 4 glowing angled gill slats recessed cleanly inside the framed radiator pocket
        for g_i in range(4):
            t_g = (g_i + 0.5) / 4.0
            gx = -0.98 * (1.0 - t_g) + (-1.54) * t_g
            gy = sy * (1.13 * (1.0 - t_g) + 0.86 * t_g)
            gz = 2.305 * (1.0 - t_g) + 2.39 * t_g
            slat = kit.make_oriented_box(
                f"turret_gill_slat_{int(sy+1)}_{g_i}",
                (gx + 0.026, gy, gz - 0.055),
                (gx - 0.026, gy, gz + 0.055),
                width=0.12,
                height=0.022,
                mat=mats["cyan_core"],
                bevel=0.003,
            )
            if slat:
                objs.append(slat)

    for sy, m, p_hit, n_hit in vls_mounts:
        # Coaxial machined silo liner + flush glowing cyan torus launch ring + warhead along local shoulder normal!
        liner = kit.make_cylinder_between(
            f"turret_vls_ring_{int(sy+1)}_{m}",
            tuple(p_hit - n_hit * 0.09),
            tuple(p_hit + n_hit * 0.010),
            0.099,
            0.097,
            segments=28,
            mat=mats["graphite_mech"],
        )
        if liner:
            objs.append(liner)
        objs.append(
            _oriented_torus_ring(
                f"turret_vls_glow_{int(sy+1)}_{m}",
                tuple(p_hit + n_hit * 0.013),
                tuple(n_hit),
                0.076,
                0.018,
                major_seg=28,
                minor_seg=8,
                mat=mats["cyan_core"],
            )
        )
        launch_dir = Vector((0.30, 0.0, 0.954)).normalized()
        p_b0 = p_hit - launch_dir * 0.025
        p_b1 = p_hit + launch_dir * 0.060
        p_tip = p_hit + launch_dir * 0.110
        w_body = kit.make_cylinder_between(
            f"turret_vls_warhead_base_{int(sy+1)}_{m}",
            tuple(p_b0),
            tuple(p_b1),
            0.040,
            0.028,
            segments=16,
            mat=mats["steel_machined"],
        )
        w_tip = kit.make_cylinder_between(
            f"turret_vls_warhead_tip_{int(sy+1)}_{m}",
            tuple(p_b1),
            tuple(p_tip),
            0.028,
            0.004,
            segments=16,
            mat=mats["steel_machined"],
        )
        if w_body:
            objs.append(w_body)
        if w_tip:
            objs.append(w_tip)

    # =========================================================================
    # 4. GOLDBERG HEXAGONAL GEODESIC QUANTUM FORCEFIELD GENERATOR DOME
    # =========================================================================
    dome_c = (-0.24, 0.0, 2.90)
    objs.append(
        kit.make_lathe(
            "turret_forcefield_collar",
            [(dome_c[2] - 0.02, 0.58), (dome_c[2] + 0.07, 0.55), (dome_c[2] + 0.11, 0.50)],
            axis_origin=(dome_c[0], dome_c[1], 0.0),
            axis="Z",
            segments=28,
            mat=mats["carapace_slate"],
            bevel=0.012,
        )
    )
    objs.append(
        kit.make_torus_ring(
            "turret_forcefield_rim",
            (dome_c[0], dome_c[1], dome_c[2] + 0.09),
            0.49,
            0.020,
            axis="Z",
            major_seg=28,
            minor_seg=8,
            mat=mats["filament"],
        )
    )
    objs.append(
        kit.make_geodesic_shield_dome(
            "turret_forcefield_geodesic",
            (dome_c[0], dome_c[1], dome_c[2] + 0.09),
            0.48,
            0.48,
            0.41,
            mat_lattice=mats["cyan_core"],
            mat_pane=mats["shield_pane"],
            subdivisions=2,
            rib_thickness=0.016,
            pane_recess=-0.013,
        )
    )

    # =========================================================================
    # 5. SINGLE 550mm QUANTUM RAILGUN + 4 FLOATING ACCELERATOR RINGS
    # =========================================================================
    bz = 2.38
    # Smooth organic teardrop mantlet shroud flowing from turret nose (`x = 0.85..2.08`)
    objs.append(
        kit.make_lathe(
            "railgun_organic_mantlet",
            [(0.85, 0.48), (1.28, 0.45), (1.76, 0.37), (2.06, 0.29)],
            axis_origin=(0.0, 0.0, bz),
            axis="X",
            segments=28,
            mat=mats["carapace_slate"],
        )
    )
    # Recessed mechanical pre-accelerator coil chamber right ahead of mantlet (`x = 2.02..2.58`, matches 01_nimbus.jpg!)
    objs.append(
        kit.make_lathe(
            "railgun_prechamber_core",
            [(2.02, 0.23), (2.60, 0.21)],
            axis_origin=(0.0, 0.0, bz),
            axis="X",
            segments=22,
            mat=mats["graphite_mech"],
        )
    )
    for pc in range(5):
        px_c = 2.12 + pc * 0.09
        objs.append(
            kit.make_torus_ring(
                f"railgun_precoil_{pc}",
                (px_c, 0.0, bz),
                0.225,
                0.014,
                axis="X",
                major_seg=22,
                minor_seg=6,
                mat=mats["cyan_deep"],
            )
        )

    # Sculpted upper & lower liquid-titanium barrel guide rails (`x = 2.05..5.28`)
    objs.append(
        kit.make_prism_z(
            "railgun_upper_guide",
            [(2.05, -0.18), (5.28, -0.15), (5.28, 0.15), (2.05, 0.18)],
            bz + 0.105,
            bz + 0.245,
            top_inset=0.18,
            mat=mats["carapace_silver"],
            bevel=0.022,
        )
    )
    objs.append(
        kit.make_prism_z(
            "railgun_lower_guide",
            [(2.05, -0.18), (5.28, -0.15), (5.28, 0.15), (2.05, 0.18)],
            bz - 0.245,
            bz - 0.105,
            top_inset=0.0,
            mat=mats["carapace_slate"],
            bevel=0.022,
        )
    )

    # Recessed glowing quantum plasma accelerator core (`x = 2.55..5.25`) + 7 internal containment ribs!
    objs.append(
        kit.make_box("railgun_plasma_deep", (2.55, -0.115, bz - 0.105), (5.25, 0.115, bz + 0.105), mat=mats["cyan_deep"], bevel=0.008)
    )
    objs.append(
        kit.make_box("railgun_plasma_filament", (2.56, -0.130, bz - 0.040), (5.25, 0.130, bz + 0.040), mat=mats["cyan_core"], bevel=0.005)
    )
    for r_i in range(7):
        rx_rib = 2.70 + r_i * 0.36
        objs.append(
            kit.make_box(
                f"railgun_containment_rib_{r_i}",
                (rx_rib - 0.022, -0.142, bz - 0.11),
                (rx_rib + 0.022, 0.142, bz + 0.11),
                mat=mats["graphite_mech"],
                bevel=0.005,
            )
        )

    # 4 Prominent Floating Electromagnetic Accelerator Rings (`x = 2.86, 3.28, 3.70, 4.12`)
    for i, rx in enumerate((2.86, 3.28, 3.70, 4.12)):
        r_maj = 0.36 - i * 0.010
        # Outer machined brushed-titanium torus collar
        objs.append(
            kit.make_lathe(
                f"railgun_float_ring_{i}",
                [
                    (rx - 0.065, r_maj - 0.04),
                    (rx - 0.050, r_maj + 0.03),
                    (rx + 0.050, r_maj + 0.03),
                    (rx + 0.065, r_maj - 0.04),
                ],
                axis_origin=(0.0, 0.0, bz),
                axis="X",
                segments=28,
                mat=mats["steel_machined"],
                bevel=0.010,
            )
        )
        # Inner glowing quantum plasma ring
        objs.append(
            kit.make_torus_ring(
                f"railgun_float_glow_{i}",
                (rx, 0.0, bz),
                r_maj - 0.045,
                0.024,
                axis="X",
                major_seg=28,
                minor_seg=8,
                mat=mats["cyan_core"],
            )
        )

    # Streamlined Cylindrical Muzzle Shroud (`x = 5.16..5.90`) + deep glowing 550mm bore!
    muzzle_shroud = kit.make_lathe(
        "railgun_muzzle_shroud",
        [(5.16, 0.25), (5.26, 0.285), (5.80, 0.275), (5.90, 0.225)],
        axis_origin=(0.0, 0.0, bz),
        axis="X",
        segments=28,
        mat=mats["carapace_slate"],
        bevel=0.012,
    )
    bore_cut = kit.make_lathe("railgun_muzzle_bore_cut", [(5.62, 0.155), (5.96, 0.165)], axis_origin=(0.0, 0.0, bz), axis="X", segments=24, mat=mats["graphite_mech"])
    kit.boolean_cut(muzzle_shroud, bore_cut, delete_cutter=True)
    objs.append(muzzle_shroud)

    objs.append(
        kit.make_lathe("railgun_muzzle_bore_glow", [(5.60, 0.145), (5.84, 0.145)], axis_origin=(0.0, 0.0, bz), axis="X", segments=24, mat=mats["cyan_core"])
    )
    objs.append(
        kit.make_torus_ring("railgun_muzzle_rim", (5.86, 0.0, bz), 0.155, 0.020, axis="X", major_seg=24, minor_seg=8, mat=mats["steel_machined"])
    )

    print(f"[nimbus] Built {len(objs)} organic Subsurf + mechanical Blender meshes", flush=True)
    bake_dir = output / "baked"
    baked = kit.smart_uv_and_bake_pbr(
        objs,
        bake_dir,
        tex_size=tex_size,
        glb_name="nimbus_t3000.glb",
        turret_pivot=(-0.18, 0.0, Z_SPLIT),
        default_smooth_angle=38.0,
        use_weighted_normals=True, **options,
    )

    if run_compile:
        from aaa_build import compile_recipe
        from aaa_recipe import MODELS
        compile_recipe(output, MODELS["nimbus"], tex_size)
        baked["studio_dir"] = output / "studio"

    return baked


def phase4(m):
    import numpy as np
    m.dome(-.24,0,3.001,.483,.396)
    x, y, z = m.center.T
    m.keep &= ~m.select("flank_fairing|drone_disc|railgun_float_ring|railgun_containment|railgun_muzzle_shroud")
    m.keep &= ~((x>2.54) & (x<5.18) & (abs(y)<.45) & (abs(z-2.38)<.445) &
                np.isin(m.mat, ["cyan_core","cyan_deep","filament"]))
    # Fold the port and starboard chines into flatter, stepped reflections.
    for pattern, h in [("droplet_carapace",1.17), ("stingray_carapace",2.32)]:
        k = m.select(pattern)
        p = m.p[k].copy()
        fold = np.maximum(0, 1-abs(p[...,2]-h)/.185)
        p[...,1] *= 1-.022*(1-fold)
        m.p[k] = p
        normal = m.n[k]
        normal[...,2] += .45*np.sign(p[...,2]-h)*fold
        m.n[k] = normal/np.linalg.norm(normal,axis=-1,keepdims=True)
        # Pick the outermost skin along a swept line in each elevation. Split
        # the inlay at the drone door and gills instead of bridging apertures.
        for side in (-1, 1):
            last = None
            for u in np.linspace(-2.75, 2.85 if h<2 else 1.48, 70):
                level = h-.12+.038*u*u
                hit = ((p[...,0].min(1) <= u) & (p[...,0].max(1) >= u) &
                       (p[...,2].min(1) <= level) & (p[...,2].max(1) >= level))
                q = p[hit]
                if not len(q):
                    last = None
                    continue
                proj = q[..., [0,2]]
                weight = np.einsum("ij,ijk->ik", [u,level]-proj[:,0],
                                   np.linalg.pinv(proj[:,1:]-proj[:,:1]))
                bary = np.c_[1-weight.sum(1),weight]
                depth = (bary*q[...,1]).sum(1)*side
                extent = depth[bary.min(1)>-1e-5].max(initial=0)
                point = np.array([u,side*(extent+.003),level])
                if last is not None and extent>.32 and np.linalg.norm(point-last)<.155:
                    m.beam(last, point, .021,.036,"gun",.005)
                    if u>.86 or u< -1.84:
                        offset = np.array([0,side*.012,.004])
                        m.beam(last+offset,point+offset,.01,.012,"blue",.002)
                last = point if extent>.32 else None
    cowl = m.select("fluidic_cowl")
    p = m.p[cowl]
    centers = np.where(p[...,0]>0,1.94,-2.12)
    fade = np.clip((1.48-abs(p[...,0]-centers))/.65,0,1)
    p[...,2] += .191*fade*np.clip((.97-p[...,2])/.52,0,1)
    m.p[cowl] = p
    for s in (-1,1):
        for cx,cy in [(1.94,2.24),(-2.12,2.20)]:
            for j in range(-6,7):
                t = j/6
                h = .187+.28*t**6
                mid = (cx+t*1.286,s*(cy+.501),h)
                for d in (-1,1):
                    end = (mid[0]+d*.083, s*(cy+.495), h+.088)
                    m.beam(mid,end,.104,.082,"well",.013)
                a = (mid[0]-.084, s*(cy+.552),h+.119)
                b = (mid[0]+.084, s*(cy+.552),h+.119)
                m.beam(a,b,.03,.044,"ice")
            # Chamfered approach cleats bend around both ends of each track.
            for d in (-1,1):
                for i in range(4):
                    u = cx+d*(1.15+.095*i)
                    h = .107+.112*i
                    for j in (-1,1):
                        m.beam((u+.068*d,s*cy,h),(u-.046*d,s*cy+j*.40,h),.109,.091,"tread",.012)
        m.quad([(-.90,1.26*s,1.035),(-.04,1.26*s,1.035),(-.04,1.26*s,1.374),
                (-.90,1.26*s,1.374)][::-s], "bay")
        for h in (1.066,1.344):
            m.beam((-.88,1.32*s,h),(-.06,1.32*s,h),.036,.025,"blue")
        m.drone(-.445,1.424*s,1.20,s)
    # Open the entire pre-accelerator run. Keep both support rails and the
    # physical muzzle at the original 550 mm hardpoint.
    m.keep &= ~m.select("railgun_plasma")
    m.tube((2.47,0,2.38),(5.72,0,2.38),.052,"ice")
    m.tube((5.69,0,2.38),(5.9,0,2.38),.231,"steel",.164,28)
    m.tube((5.76,0,2.38),(5.82,0,2.38),.237,"gun",.228,28)
    for s in (-1,1):
        m.beam((5.16,0,2.38+s*.185),(5.79,0,2.38+s*.175),.296,.132,"steel",.034)
        m.beam((2.49,.066*s,2.38),(5.71,.066*s,2.38),.022,.046,"blue")
        m.beam((2.49,.092*s,2.497),(5.30,.092*s,2.497),.042,.035,"gun")
    for i, x0 in enumerate((2.83,3.29,3.75,4.18)):
        r = .382-.011*i
        for a,b,outer,inner,mat in [(-.092,.092,r,r-.060,"steel"),
                                    (-.038,.038,r+.006,r-.026,"gun"),
                                    (-.066,.066,r-.058,r-.088,"blue"),
                                    (.080,.094,r-.013,r-.033,"ice")]:
            m.tube((x0+a,0,2.38),(x0+b,0,2.38),outer,mat,inner,28)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=4096)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_nimbus(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
