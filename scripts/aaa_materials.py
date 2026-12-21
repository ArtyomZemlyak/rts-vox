"""Shared Cycles shader fields. No Blender dependency at import time."""
from contextlib import contextmanager
import hashlib
import numpy as np
from scipy.ndimage import gaussian_filter


PAINT = {"sand", "khaki", "ochre", "carbide", "obsidian", "satin_graphite",
         "armor_primary", "armor_dark", "armor_light"}
STEEL = {"gun", "steel", "gunmetal", "steel_machined", "brushed_gunmetal",
         "machinery", "titanium", "exposed_alloy"}
RUBBER = {"track_rubber", "vulcanized", "rubber", "belt"}


def substrate(name, metal, rough):
    if name in PAINT:
        return .10, np.clip(rough, .44, .54).item()
    if name in STEEL:
        return .90, np.clip(rough, .235, .345).item()
    if name in RUBBER:
        return 0., .84
    if name in {"carapace_silver", "carapace_slate", "smoked_titanium"}:
        return .88, .22 if name == "carapace_silver" else .265
    return metal, rough


def part_phase(part_id):
    """Stable offsets in a periodic field, independent of join/clip order."""
    digest = hashlib.sha256(part_id.encode("utf8")).digest()
    return tuple(int.from_bytes(digest[i:i+2], "little") / 65536 for i in (0, 2, 4))


def grain_ratio(micro_linear, lo=.68, hi=1.32):
    return np.clip(micro_linear / max(float(np.mean(micro_linear)), .02), lo, hi)


def finish_tile(finish, size=512):
    """Linear scalar ratio/2, score depth, mill streaks. No baked light.

    Independent implementation inspired by cpp-3d-styles wet-enamel and
    reaction/metal (MIT, see skills/aaa-3d-pbr/NOTICE.md).
    """
    rng = np.random.default_rng(finish.seed)
    def field(sigma):
        x = gaussian_filter(rng.standard_normal((size, size)), sigma, mode="wrap")
        # Odd compression and paired opposite phases preserve the mean after clipping.
        diff = x - np.roll(x, size//2, axis=0)
        return np.tanh(diff / max(diff.std(), 1e-8))
    grain = grain_ratio(.4 + .15 * field(size*.008))
    roll = field((size*.009, size*.105))
    depth = np.zeros_like(roll)
    y, x = np.indices(depth.shape) / size
    for u, v, angle, length, width, intensity in rng.uniform(
            [0,0,-.55,.045,.009,.46], [1,1,.25,.135,.017,1.], (12,6)):
        dx, dy = (x-u+.5) % 1-.5, (y-v+.5) % 1-.5
        s, c = np.sin(angle), np.cos(angle)
        along = (dx*c + dy*s) / length
        across = (dy*c - dx*s) / width
        profile = np.maximum(0, 1 - along**2 - np.abs(across))
        depth = np.maximum(depth, intensity*profile)
    return np.rint(255*np.stack((grain/2, depth, .5+.5*roll), -1)).astype(np.uint8)


def bind_finish(obj):
    if not any(m and m.get("v6") for m in obj.data.materials):
        return None
    name = obj.get("part_id", obj.name)
    phase = part_phase(name)
    mesh = obj.data
    attr = mesh.attributes.new("finish_phase", "FLOAT_VECTOR", "POINT")
    attr.data.foreach_set("vector", np.tile(np.float32(phase), len(mesh.vertices)))
    if obj.get("lathe"):
        attr = mesh.attributes.new("lathe", "FLOAT", "POINT")
        attr.data.foreach_set("value", np.ones(len(mesh.vertices), np.float32))
    return dict(part_id=name, phase=phase, lathe=bool(obj.get("lathe")))


def weather(nt, bsdf, pigment, edge, dirt, gain, metal, team=False, *,
            finish=None, fields=None, height=None, local=None):
    """Use one wear mask W and one deposition mask D for all reflectance channels."""
    def connect(value, socket):
        if hasattr(value, "node"):
            nt.links.new(value, socket)
        else:
            socket.default_value = value

    def math_node(op, a, b=0., clamp=True):
        node = nt.nodes.new("ShaderNodeMath")
        node.operation = op
        node.use_clamp = clamp
        connect(a, node.inputs[0])
        connect(b, node.inputs[1])
        return node.outputs[0]

    def mix(a, b, weight, color=False):
        node = nt.nodes.new("ShaderNodeMix")
        node.data_type = "RGBA" if color else "FLOAT"
        connect(weight, node.inputs["Factor"])
        connect(a, node.inputs["A"])
        connect(b, node.inputs["B"])
        return node.outputs["Result"]

    geom = nt.nodes.new("ShaderNodeNewGeometry")
    noise = nt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 31.
    nt.links.new(geom.outputs["Position"], noise.inputs["Vector"])
    point = geom.outputs["Pointiness"]
    convex = math_node("MULTIPLY", math_node("SUBTRACT", point, .555), 16.)
    cavity = math_node("MULTIPLY", math_node("SUBTRACT", .48, point), 11.)
    ao = nt.nodes.new("ShaderNodeAmbientOcclusion")
    ao.samples = 4
    ao.only_local = True
    ao.inputs["Distance"].default_value = .065
    exposed = ao.outputs["AO"]
    breakup = math_node("MULTIPLY", math_node("SUBTRACT", noise.outputs["Fac"], .565), 6.)
    wear = math_node("MULTIPLY", math_node("MULTIPLY", convex, exposed),
                     math_node("MULTIPLY", breakup, min(1., gain*2.7)))
    deposit = math_node("MULTIPLY", cavity, math_node("SUBTRACT", 1., exposed))
    grime = math_node("MULTIPLY", deposit, math_node("SUBTRACT", 1., wear))
    wear.node.label, grime.node.label = "W • exposed convex wear", "D • cavity deposits"
    rough = bsdf.inputs["Roughness"]
    r = rough.links[0].from_socket if rough.is_linked else rough.default_value
    if team:
        metal = min(metal, .12)
    primer = bare = oxide = None
    if fields:
        grain, depth, streak = fields
        if height is None and (finish.rolled or finish.scratches):
            height = .5
        if finish.grain:
            node = nt.nodes.new("ShaderNodeMixRGB")
            node.name = "LinearGrain"
            node.blend_type = "MULTIPLY"
            node.inputs[0].default_value = finish.grain
            connect(pigment, node.inputs[1])
            connect(math_node("MULTIPLY", grain, 2., False), node.inputs[2])
            pigment = node.outputs[0]
        if finish.rolled:
            # Only side-facing armour. BOX projects X horizontally on +/-Y.
            xyz = nt.nodes.new("ShaderNodeSeparateXYZ")
            connect(geom.outputs["Normal"], xyz.inputs[0])
            flank = math_node("ABSOLUTE", xyz.outputs["Y"])
            amount = math_node("MULTIPLY", flank, finish.rolled)
            r = mix(r, streak, amount)
            height = mix(height, streak, amount)
        if finish.scratches:
            enable = nt.nodes.new("ShaderNodeValue")
            enable.name = "ScoreEnable"
            enable.outputs[0].default_value = 1.
            depth = math_node("MULTIPLY", enable.outputs[0],
                              math_node("MULTIPLY", depth, math_node("MULTIPLY", convex, exposed)))
            def threshold(t):
                return math_node("MULTIPLY", math_node("SUBTRACT", depth, t), 10.)
            primer, bare = threshold(finish.primer), threshold(finish.bare)
            height = math_node("SUBTRACT", height, math_node("MULTIPLY", depth, .21))
    if finish and finish.lathe_pitch_m:
        ring = nt.nodes.new("ShaderNodeAttribute")
        ring.attribute_name = "lathe"
        xy = nt.nodes.new("ShaderNodeVectorMath")
        xy.operation = "MULTIPLY"
        connect(local, xy.inputs[0])
        xy.inputs[1].default_value = (1,1,0)
        radius = nt.nodes.new("ShaderNodeVectorMath")
        radius.operation = "LENGTH"
        connect(xy.outputs[0], radius.inputs[0])
        phase = math_node("MULTIPLY", radius.outputs["Value"], 2*np.pi/finish.lathe_pitch_m, False)
        grooves = math_node("SINE", phase, clamp=False)
        strength = math_node("MULTIPLY", ring.outputs["Fac"], .09)
        relief = math_node("MULTIPLY", grooves, strength, False)
        height = math_node("ADD", height if height is not None else .5, relief)
        r = math_node("ADD", r, relief)
    if finish and finish.oxide:
        oxide = math_node("MULTIPLY", finish.oxide, math_node("MULTIPLY", deposit, breakup))
    color = mix(mix(pigment, (*edge, 1.), wear, True), (*dirt, 1.), grime, True)
    worn_roughness = mix(r, .39, wear)
    worn_roughness.node.name = "PanelRoughness"
    r = mix(worn_roughness, .89, grime)
    substrate = nt.nodes.new("ShaderNodeValue")
    substrate.name = "PanelMetal"
    substrate.outputs[0].default_value = metal
    m = mix(mix(substrate.outputs[0], .91, wear), .025, grime)
    for mask, rgb, roughness, metallic in (
            (oxide, (.18,.073,.032,1.), .83, .04),
            (primer, (.22,.18,.145,1.), .64, .02),
            (bare, (.48,.49,.5,1.), .32, .94)):
        if mask is not None:
            color, r, m = mix(color, rgb, mask, True), mix(r, roughness, mask), mix(m, metallic, mask)
    connect(color, bsdf.inputs["Base Color"])
    connect(r, rough)
    connect(m, bsdf.inputs["Metallic"])
    return height


def team_paint(panel, name="team_paint", *, metallic_scale=.10, undercoat=.76):
    """Copy the underlying panel field and bump graph. Only change pigment and fresh M."""
    mat = panel.copy()
    mat.name = name
    tree = mat.node_tree
    for key in ("ScoreEnable", "LinearGrain"):
        node = tree.nodes.get(key)
        if node:
            if key == "ScoreEnable":
                node.outputs[0].default_value = 0.
            else:
                node.inputs[0].default_value *= .4
    pigment = tree.nodes.get("PanelPigment")
    metallic = tree.nodes.get("PanelMetal")
    if pigment is None or metallic is None or "em_rgb" in mat or "team" not in name.lower():
        raise ValueError("Team paint requires a non-emissive V5 panel and team name")
    pigment.outputs[0].default_value = (undercoat,)*3 + (1.,)
    detail = tree.nodes.get("PanelDetail")
    if detail is not None:
        # Keep the co-registered bolt/seam relief without the panel's dye.
        tree.links.new(pigment.outputs[0], detail.inputs["A"])
    metallic.outputs[0].default_value = metallic_scale
    return mat


def chip_leading_edges(obj):
    """Expose the forward bevel of thin IFF plates without adding any faces."""
    mesh = obj.data
    if len(mesh.materials) != 1 or "team" not in mesh.materials[0].name.lower():
        return
    broad = max(mesh.polygons, key=lambda p: p.area)
    # Oblique bevels between face and sidewall, excluding the broad paint
    # surface, vertical end caps and the rear edge.
    chips = [p.index for p in mesh.polygons if p.normal.x > .38
             and .48 < abs(p.normal.dot(broad.normal)) < .88 and p.area < .2*broad.area]
    if chips:
        metal_chips(obj, chips)


def metal_chips(obj, face_indices, name="exposed_alloy"):
    """Expose already partitioned faces of a painted panel, without overlay geometry."""
    mesh = obj.data
    indices = sorted(set(face_indices))
    if not indices or indices[0] < 0 or indices[-1] >= len(mesh.polygons) or "team" in name.lower():
        raise ValueError("Invalid chip selection or material name")
    faces = [mesh.polygons[i] for i in indices]
    slot = faces[0].material_index
    panel = mesh.materials[slot]
    if any(f.material_index != slot for f in faces) or "team" not in panel.name.lower():
        raise ValueError("Select faces from one team-painted panel")
    chip = panel.copy()
    chip.name = name
    tree = chip.node_tree
    tree.nodes["PanelMetal"].outputs[0].default_value = .92
    tree.nodes["PanelPigment"].outputs[0].default_value = (.44, .42, .39, 1.)
    # Retain the same cavity and height field on both sides of the boundary.
    base = tree.nodes["PanelRoughness"].inputs["A"]
    for link in list(base.links):
        tree.links.remove(link)
    base.default_value = .43
    mesh.materials.append(chip)
    for face in faces:
        face.material_index = len(mesh.materials)-1
    return chip


def constant_emission(mat):
    """Only trust a direct Principled output whose actual values match its swatch."""
    tree = mat.node_tree
    output = next((n for n in tree.nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output), None)
    if not output or not output.inputs["Surface"].is_linked:
        return False
    node = output.inputs["Surface"].links[0].from_node
    if node.type != "BSDF_PRINCIPLED":
        return False
    color = node.inputs.get("Emission Color") or node.inputs.get("Emission")
    strength = node.inputs.get("Emission Strength")
    if color is None or color.is_linked or (strength and strength.is_linked):
        return False
    power = strength.default_value if strength else 1.
    values = [c*power for c in color.default_value[:3]]
    if "em_rgb" not in mat:
        return not any(values)
    rgb = [round(255*(12.92*c if c <= .0031308 else 1.055*c**(1/2.4)-.055)) for c in values]
    return rgb == list(mat["em_rgb"])


@contextmanager
def temporary_emission(materials, channel):
    saved, temporary = [], []
    try:
        for mat in materials:
            tree = mat.node_tree
            out = next((n for n in tree.nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output), None)
            if not out or not out.inputs["Surface"].links:
                raise ValueError(f"{mat.name} has no active surface")
            socket = out.inputs["Surface"]
            link = socket.links[0]
            bsdf = link.from_node
            if bsdf.type != "BSDF_PRINCIPLED" or channel not in bsdf.inputs:
                raise ValueError(f"{mat.name} lacks Principled {channel}")
            saved.append((tree, link.from_socket, socket))
            tree.links.remove(link)
            em = tree.nodes.new("ShaderNodeEmission")
            temporary.append((tree, em))
            source = bsdf.inputs[channel]
            if source.is_linked:
                tree.links.new(source.links[0].from_socket, em.inputs["Color"])
            else:
                v = source.default_value
                em.inputs["Color"].default_value = (v,v,v,1.) if isinstance(v, (int,float)) else tuple(v)
            tree.links.new(em.outputs[0], socket)
        yield
    finally:
        for tree, node in temporary:
            tree.nodes.remove(node)
        for tree, source, target in saved:
            tree.links.new(source, target)
