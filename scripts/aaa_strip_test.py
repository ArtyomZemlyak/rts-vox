"""Matched Cycles reflection sweep. Run with the project's bpy interpreter."""
import argparse
import json
from pathlib import Path
import tempfile

import numpy as np
from PIL import Image, ImageDraw

from aaa_recipe import sha


def continuity(on, off):
    """Measure loss of highlight support and temporal jumps against smooth geometry."""
    if on.shape != off.shape or len(on) < 3 or not np.isfinite([on, off]).all():
        raise ValueError("Invalid sweep")
    # Use a fixed threshold for the entire sweep. Exclude black background.
    peak = np.percentile(off, 99.5)
    if peak < .005:
        raise ValueError("No reference reflection")
    region = off.max(0) > .12*peak
    if not region.any():
        raise ValueError("Empty sweep")
    a, b = on[:,region], off[:,region]
    response = np.abs(a-b)
    jump = np.abs(np.diff(a-b, axis=0)).mean(1)/peak
    lost = ((a < .20*b) & (b > .35*peak)).sum(1)/np.maximum(1,(b > .35*peak).sum(1))
    motion = np.abs(np.diff(b,axis=0)).mean()/peak
    # A shifted matte panel can retain the highlight while sliding its edge.
    # V6 calibrated matched P95 <= .118 vs deliberately shifted >= .259.
    p95 = float(np.percentile(response,95)/peak)
    return dict(peak=float(peak), active_pixels=int(region.sum()), motion=float(motion),
                mean_delta=float(response.mean()/peak), p95_delta=p95,
                lost=lost.tolist(), jumps=jump.tolist(), worst_pair=int(jump.argmax()),
                passed=bool(motion > .002 and response.mean()/peak > .0001
                            and lost.max() < .03 and jump.max() < .15 and p95 < .16))


def registration(reference, candidate):
    """Registered UV loop arrays must match, even on a featureless surface."""
    if reference.shape != candidate.shape or not np.array_equal(reference, candidate):
        raise ValueError("UV registration mismatch")


def sheet(path, frames, positions, peak):
    h, w = frames[0][0].shape[:2]
    canvas = Image.new("RGB", (2*w+3, 32+len(positions)*(h+3)), "#0a101b")
    draw = ImageDraw.Draw(canvas)
    for col, label in enumerate(("Bump ON", "Bump OFF")):
        x = col*(w+3)
        draw.text((x+12,9), label+"   /   linear specular sweep", fill="#b9ddf7")
        for i, pixels in enumerate(frames[col]):
            y = 32+i*(h+3)
            # One exposure for both columns and every light position.
            rgb = np.maximum(0,pixels[:,:,:3]) / peak
            rgb = (rgb/(1+rgb))**(1/2.2)
            canvas.paste(Image.fromarray(np.rint(rgb*255).astype("uint8")), (x,y))
            draw.text((x+9,y+7), f"{i+1:02d}   {positions[i]:+.2f}", fill="#96c7ed")
    canvas.save(path, quality=91, subsampling=0)


def render(glb, out, steps=7, width=512, samples=96):
    import bpy
    from mathutils import Vector
    from aaa_blender_kit import reset_scene

    reset_scene()
    scene = bpy.context.scene
    prefs = bpy.context.preferences.addons["cycles"].preferences
    devices = [d.name for d in prefs.devices if d.type=="OPTIX" and d.use]
    if not devices or scene.cycles.device != "GPU" or prefs.compute_device_type != "OPTIX":
        raise RuntimeError("OptiX required")
    if steps < 3 or width < 128 or samples < 1:
        raise ValueError("Need >=3 positions, >=128 px and positive samples")
    out.mkdir(parents=True, exist_ok=True)
    bpy.ops.import_scene.gltf(filepath=str(glb.resolve()), merge_vertices=False)
    meshes = [o for o in scene.objects if o.type == "MESH"]
    bounds = np.array([tuple(o.matrix_world @ Vector(p)) for o in meshes for p in o.bound_box])
    target = Vector((bounds.max(0)+bounds.min(0))/2)
    span = float(np.ptp(bounds,axis=0).max())
    normals = []
    for mat in {m for obj in meshes for m in obj.data.materials}:
        tree = mat.node_tree
        bsdf = next(n for n in tree.nodes if n.type=="BSDF_PRINCIPLED")
        for link in list(bsdf.inputs["Emission Strength"].links):
            tree.links.remove(link)
        bsdf.inputs["Emission Strength"].default_value = 0
        normal = bsdf.inputs["Normal"].links[0].from_node
        if normal.type != "NORMAL_MAP" or not normal.inputs["Color"].is_linked:
            raise ValueError("Missing linked normal map")
        normals.append(normal.inputs["Strength"])

    def aim(obj, vec):
        obj.location = target + Vector(vec)*span
        obj.rotation_euler = (target-obj.location).to_track_quat("-Z","Y").to_euler()

    bpy.ops.object.camera_add()
    camera = scene.camera = bpy.context.object
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = span*1.17
    aim(camera,(1.25,-2.35,1.31))
    scene.world = bpy.data.worlds.new("Negative fill")
    scene.world.color = (.008,)*3
    bpy.ops.object.light_add(type="AREA")
    strip = bpy.context.object
    strip.data.shape = "RECTANGLE"
    strip.data.size, strip.data.size_y = 2.4*span, .09*span
    strip.data.energy = 120*span**2
    strip.visible_diffuse = False
    bpy.ops.mesh.primitive_plane_add(size=1)
    card = bpy.context.object
    card.scale = (1.5*span,.55*span,1.)
    card.visible_camera = False
    black = bpy.data.materials.new("Black card")
    if bpy.app.version < (5, 0, 0):
        black.use_nodes = True
    black.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0,0,0,1)
    black.node_tree.nodes["Principled BSDF"].inputs["Specular IOR Level"].default_value = 0
    card.data.materials.append(black)
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 2
    scene.render.resolution_x = width
    scene.render.resolution_y = height = width*9//16
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_mode = "RGB"
    scene.render.use_persistent_data = True
    scene.cycles.max_bounces = 1
    scene.cycles.samples = samples
    scene.cycles.seed = 603
    scene.cycles.use_adaptive_sampling = False
    positions = np.linspace(-1.3,1.3,steps).tolist()
    frames = [[],[]]

    def shot(x):
        aim(strip,(-.45,x+.65,1.25))
        aim(card,(-.45,x+1.24,1.04))
        bpy.ops.render.render(write_still=True)
        im = bpy.data.images.load(scene.render.filepath, check_existing=False)
        pixels = np.empty(width*height*4, np.float32)
        im.pixels.foreach_get(pixels)
        bpy.data.images.remove(im)
        return pixels.reshape(height,width,4)[::-1,:,:3].copy()

    def uv(mesh):
        data = mesh.uv_layers.active.data
        a = np.empty(len(data)*2,np.float32)
        data.foreach_get("uv",a)
        return a.reshape(-1,2)

    obj = max(meshes,key=lambda o:len(o.data.polygons))
    original = obj.data
    ref = uv(original)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        scene.render.filepath = str(Path(tmp).resolve()/"linear.exr")
        for col in (0,1):
            for socket in normals:
                socket.default_value = 1-col
            for x in positions:
                registration(ref,uv(obj.data))
                frames[col].append(shot(x))
        # Deliberately break a private in-memory mesh copy. Render the same
        # central position and exercise the same gate as the matched pair.
        obj.data = original.copy()
        shifted = ref.copy()
        shifted[:,0] += .125
        obj.data.uv_layers.active.data.foreach_set("uv",shifted.ravel())
        obj.data.update()
        for socket in normals:
            socket.default_value = 1
        mid = steps//2
        broken = np.asarray([shot(x) for x in positions])
        bad = broken[mid]
        try:
            registration(ref,uv(obj.data))
        except ValueError as exc:
            negative = dict(rejected=True, error=str(exc), mesh=obj.name, shift_u=.125,
                            changed_loops=len(ref), mean_abs_rgb=float(np.abs(bad-frames[0][mid]).mean()))
        else:
            raise RuntimeError("Shifted UV escaped registration check")
        obj.data = original
    luma = np.asarray(frames) @ [.2126,.7152,.0722]
    metrics = continuity(*luma)
    negative["metrics"] = continuity(broken @ [.2126,.7152,.0722], luma[1])
    sheet(out/"strip.preview.jpg", frames, positions, metrics["peak"])
    result = dict(glb=glb.name, sha256=sha(glb), devices=devices, backend="OPTIX",
                  blender=bpy.app.version_string, resolution=[width,height], samples=samples,
                  seed=603, positions=positions, metrics=metrics, negative=negative)
    (out/"strip.json").write_text(json.dumps(result, indent=2),encoding="utf8")
    print(json.dumps(result))
    if not metrics["passed"] or negative["metrics"]["passed"]:
        raise ValueError("Reflection QA failed, inspect strip.json")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("glb",type=Path)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--steps",type=int,default=7)
    parser.add_argument("--width",type=int,default=512)
    parser.add_argument("--samples",type=int,default=96)
    render(**vars(parser.parse_args()))
