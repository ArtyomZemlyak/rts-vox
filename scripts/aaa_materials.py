"""Shared Cycles shader fields. No Blender dependency at import time."""
from contextlib import contextmanager


def weather(nt, bsdf, pigment, edge, dirt, gain, metal, team=False):
    """Use one wear mask W and one deposition mask D for all reflectance channels."""
    def connect(value, socket):
        if hasattr(value, "node"):
            nt.links.new(value, socket)
        else:
            socket.default_value = value

    def math_node(op, a, b):
        node = nt.nodes.new("ShaderNodeMath")
        node.operation = op
        node.use_clamp = True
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
    convex = math_node("MULTIPLY", math_node("SUBTRACT", point, .52), 13.)
    cavity = math_node("MULTIPLY", math_node("SUBTRACT", .48, point), 11.)
    ao = nt.nodes.new("ShaderNodeAmbientOcclusion")
    ao.samples = 4
    ao.only_local = True
    ao.inputs["Distance"].default_value = .065
    exposed = ao.outputs["AO"]
    breakup = math_node("MULTIPLY", noise.outputs["Fac"], 1.65)
    wear = math_node("MULTIPLY", math_node("MULTIPLY", convex, exposed),
                     math_node("MULTIPLY", breakup, min(1., gain*3.5)))
    deposit = math_node("MULTIPLY", cavity, math_node("SUBTRACT", 1., exposed))
    grime = math_node("MULTIPLY", deposit, math_node("SUBTRACT", 1., wear))
    wear.node.label, grime.node.label = "W • exposed convex wear", "D • cavity deposits"
    rough = bsdf.inputs["Roughness"]
    r = rough.links[0].from_socket if rough.is_linked else rough.default_value
    if team:
        metal = min(metal, .12)
    connect(mix(mix(pigment, (*edge, 1.), wear, True), (*dirt, 1.), grime, True), bsdf.inputs["Base Color"])
    worn_roughness = mix(r, .39, wear)
    worn_roughness.node.name = "PanelRoughness"
    connect(mix(worn_roughness, .89, grime), rough)
    substrate = nt.nodes.new("ShaderNodeValue")
    substrate.name = "PanelMetal"
    substrate.outputs[0].default_value = metal
    connect(mix(mix(substrate.outputs[0], .91, wear), .025, grime), bsdf.inputs["Metallic"])


def team_paint(panel, name="team_paint", *, metallic_scale=.10, undercoat=.76):
    """Copy the underlying panel field and bump graph. Only change pigment and fresh M."""
    mat = panel.copy()
    mat.name = name
    tree = mat.node_tree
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
