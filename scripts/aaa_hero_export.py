"""Standalone GLB and reference raster from the actual voxel-clipped VXM2 stream."""
import hashlib
from io import BytesIO
import json
from pathlib import Path
import struct
import subprocess
import sys

import numpy as np
from PIL import Image
from scipy import ndimage as nd

from aaa_audit import read_vxm
from aaa_measure import front_faces
from aaa_recipe import MAPS, MODELS
import hero_fx_pack as fx
from vxm2_compile import ENERGY_SHIELD_FLAG, TEAM_TINT_FLAG


def glb(v, t, maps, shield, stats, provenance, *, intact=None):
    buf = bytearray()
    views, accessors, nodes, meshes, materials, images, textures = [], [], [], [], [], [], []

    def store(data):
        buf.extend(bytes(-len(buf)%4))
        views.append(dict(buffer=0, byteLength=len(data), byteOffset=len(buf)))
        buf.extend(data)
        return len(views)-1

    def attribute(a, kind, bounds=False):
        a = a.astype("<u4" if kind=="SCALAR" else "<f4")
        item = dict(bufferView=store(a.tobytes()), type=kind, count=len(a),
                    componentType=5125 if kind=="SCALAR" else 5126)
        if bounds:
            item.update(min=a.min(0).tolist(), max=a.max(0).tolist())
        accessors.append(item)
        return len(accessors)-1

    def image(pixels):
        raw = BytesIO()
        Image.fromarray(pixels).save(raw,"WEBP",lossless=True,method=3)
        idx = len(images)
        images.append(dict(bufferView=store(raw.getvalue()),mimeType="image/webp"))
        textures.append(dict(extensions=dict(EXT_texture_webp=dict(source=idx))))
        return dict(index=idx)

    base, normal, orm, light = [image(maps[k][..., :3]) for k in MAPS]
    if shield:
        veil, bloom = image(shield[0]), image(shield[1][..., :3])
    scenes = []
    def layer_mesh(v, subset, layer, node):
        primitives = []
        offset = stats["turret_pivot_glb"] if layer else [0,0,0]
        for flag in np.unique(subset["f"]):
            use, ix = np.unique(subset["v"][subset["f"] == flag].ravel(),return_inverse=True)
            data = v[use]
            attrs = dict(POSITION=attribute(data[:,:3]-offset,"VEC3",True),
                         NORMAL=attribute(data[:,3:6],"VEC3"), TEXCOORD_0=attribute(data[:,6:8],"VEC2"),
                         TANGENT=attribute(data[:,8:12],"VEC4"))
            primitives.append(dict(attributes=attrs, indices=attribute(ix,"SCALAR"), material=len(materials)))
            name = "team" if flag & TEAM_TINT_FLAG else "alloy"
            if flag & ENERGY_SHIELD_FLAG:
                mat = dict(name="shield_dome_"+name, alphaMode="BLEND", doubleSided=False,
                           pbrMetallicRoughness=dict(baseColorTexture=veil, metallicFactor=0, roughnessFactor=.36),
                           emissiveTexture=bloom, emissiveFactor=[1,1,1])
            else:
                mat = dict(name=name,pbrMetallicRoughness=dict(baseColorTexture=base,metallicRoughnessTexture=orm),
                           normalTexture=normal,occlusionTexture=orm,emissiveTexture=light,emissiveFactor=[1,1,1])
            materials.append(mat)
        scenes[-1]["nodes"].append(len(nodes))
        nodes.append(dict(name=node, mesh=len(meshes), translation=offset))
        meshes.append(dict(name=node, primitives=primitives))
    for vertices, triangles in ([intact, (v, t)] if intact else [(v, t)]):
        scenes.append(dict(nodes=[]))
        for layer, node in enumerate(("hull_body", "turret_body")):
            subset = triangles[triangles["l"] == layer]
            if len(subset):
                layer_mesh(vertices, subset, layer, node)
    if intact:
        scenes[0]["name"], scenes[1]["name"] = "Intact", "Damage"
        provenance = dict(provenance, intact_scene=True)
    buf.extend(bytes(-len(buf)%4))
    doc = dict(asset=dict(version="2.0",generator="RTS VOX / Phase 6" if intact else "RTS VOX / Phase 5"),
               scenes=scenes,scene=0,nodes=nodes,meshes=meshes,materials=materials,
               buffers=[dict(byteLength=len(buf))],bufferViews=views,accessors=accessors,
               images=images,textures=textures,extensionsUsed=["EXT_texture_webp"],
               extensionsRequired=["EXT_texture_webp"],extras=dict(vxm2=stats,**provenance))
    return encode_glb(doc, buf)


def encode_glb(doc, buf):
    meta = json.dumps(doc,separators=(",",":"),allow_nan=False).encode()
    meta += b" "*(-len(meta)%4)
    return (struct.pack("<4sIII4s",b"glTF",2,28+len(meta)+len(buf),len(meta),b"JSON")+
            meta+struct.pack("<I4s",len(buf),b"BIN\0")+buf)


def render(v, t, maps, shield, path, direction, *, studio=False):
    """Orthographic material study. Rasterize the transparent surface separately."""
    width, height = 1536, 864
    eye = np.array(direction, float)
    eye /= np.linalg.norm(eye)
    right = np.cross([0,1,0], eye)
    right /= np.linalg.norm(right)
    up = np.cross(eye, right)
    projected = v[:,:3] @ np.stack((right,-up,eye),1)
    screen = np.array([width,height])
    scale = .87*min(screen/np.ptp(projected[:,:2],axis=0))
    xy = (projected[:,:2]-(projected[:,:2].max(0)+projected[:,:2].min(0))*.5)*scale+screen*.5
    depth = projected[:,2]+30
    bg = np.linspace([.028,.047,.075],[.104,.134,.161],height)[:,None,:]
    canvas = np.repeat(bg,width,1).reshape(-1,3)
    z = np.zeros(len(canvas))
    glow = np.zeros_like(canvas)
    for energy in (False,True):
        group = t[((t["f"] & ENERGY_SHIELD_FLAG)!=0)==energy]
        ids = group["v"]
        if not len(ids):
            continue
        coords = xy[ids]
        pixels, tri, inv = front_faces(coords,depth[ids],width,height)
        for start in range(0,len(pixels),160000):
            sl = slice(start,start+160000)
            pix, f = pixels[sl], tri[sl]
            delta = np.stack((pix%width,pix//width),1)+.5-coords[f,0]
            bc = np.einsum("ij,ijk->ik",delta,inv[f])
            bary = np.c_[1-bc.sum(1),bc]
            attr = np.einsum("ij,ijk->ik",bary,v[ids[f]])
            uv = np.clip(attr[:,6:8],0,.999999)
            def tex(a):
                i, j = (uv*len(a)).astype(int).T
                return a[j,i]/255
            if energy:
                veil = tex(shield[0])
                alpha = veil[:,3:] * (attr[:,:3]@eye+30 >= z[pix])[:,None]
                glow[pix] = tex(shield[1])[:,:3]**2.2 * alpha*2
                canvas[pix] += alpha*(veil[:,:3]**2.2-canvas[pix])
                continue
            z[pix] = attr[:,:3]@eye+30
            c = tex(maps["albedo"])[:,:3]**2.2
            c[group["f"][f] & TEAM_TINT_FLAG != 0] *= [.16,.49,.92]
            n = attr[:,3:6]
            tangent = attr[:,8:11]
            bitangent = np.cross(n,tangent)*attr[:,11:]
            bump = tex(maps["normal"])[:,:3]*2-1
            n = tangent*bump[:,:1]+bitangent*bump[:,1:2]+n*bump[:,2:]
            n /= np.maximum(1e-8,np.linalg.norm(n,axis=1,keepdims=True))
            ao,r,m = np.split(tex(maps["orm"])[:,:3],3,1)
            key = np.array([.38,.81,.45])
            half = (key+eye)/np.linalg.norm(key+eye)
            spec = np.maximum(0,n@half)[:,None]**(4+65*(1-r))
            fresnel = (1-abs(n@eye)[:,None])**4
            illumination = .39+.32*n[:,1:2]+1.05*np.maximum(0,n@key)[:,None]
            reflection = 2*n*(n@eye)[:,None]-eye
            sky = np.clip(.28+reflection[:,1:2]*.56,.04,.79)
            strip = np.exp(-((reflection[:,1:2]-.43)/.105)**2)
            env = (sky+strip*(1-r)**2)*[.64,.82,1.]
            canvas[pix] = ao*(c*illumination*(1-.65*m) + (.038+m*c)*(spec*1.85+env) + fresnel*[.11,.16,.22])
            glow[pix] = tex(maps["emissive"])[:,:3]**2.2 * 3.2
    if studio or path.name.endswith(".preview.jpg"):
        # Depth-aware contact shading on the decoded mesh. Ignore the backdrop
        # and large discontinuities, where a silhouette is not an occluder.
        depth = z.reshape(height,width)
        occ = np.zeros_like(depth)
        for radius in (4,13,35):
            for dx,dy in ((1,0),(0,1),(-1,0),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)):
                gap = (np.roll(depth,(radius*dy,radius*dx),(0,1))-depth)*scale/radius
                occ += np.clip(gap-.48,0,1)*np.clip(2-gap*.23,0,1)
        canvas *= np.exp(-occ.reshape(-1,1)*.063)
        yy,xx = np.indices(depth.shape)
        foot = (xy[:,1].max()-height*.022)
        shadow = np.exp(-((xx-width*.5)/(width*.31))**2-((yy-foot)/(height*.085))**2)
        canvas[z==0] *= (1-.76*shadow.reshape(-1,1)[z==0])
    canvas = (canvas+glow).reshape(height,width,3)
    canvas += .22*nd.gaussian_filter(glow.reshape(canvas.shape),(5,5,0))
    im = Image.fromarray(fx.codec.quant(fx.codec.srgb(canvas/(1+canvas*.72))))
    if path.name.endswith(".preview.jpg"):
        im.resize((1152,648),Image.Resampling.LANCZOS).save(path,quality=95,subsampling=0)
        return
    im.save(path)
    subprocess.run([sys.executable,"-B",str(Path(__file__).with_name("image-preview.py")),
                    str(path),"--max-dimension","1080"],check=True)


def export(entry, folder, stats=None):
    vxm = folder/"model.vxm"
    data = read_vxm(vxm,include_mesh=True)
    frame = data["frames"][0]
    if stats is None:
        from aaa_hero_mesh import Sculpt
        from importlib import import_module
        stats = json.loads((folder/"stats.json").read_text("utf8"))
        model = Sculpt(Path(entry["baked_dir"])/entry["glb_name"])
        import_module(MODELS[entry["id"]].builder).phase4(model)
        stats["input_tris"] = int(model.keep.sum())+sum(len(p) for p,*_ in model.extra)
        stats["pivot_error_m"] = round(float(np.linalg.norm(model.pivot-np.array(MODELS[entry["id"]].physics.bearing))
                                             *stats["scale_m"]),6)
    stats["turret_pivot_glb"] = list(MODELS[entry["id"]].physics.bearing)
    body = json.loads((folder/"body.json").read_bytes())
    stats["barrels"] = body["frames"][0]["barrels"]
    v, t = frame["mesh_vertices"].copy(), frame["mesh_triangles"]
    stats.update(version=data["version"],sliced_verts=len(v),sliced_tris=len(t),vxm_bytes=vxm.stat().st_size,
                 texture_bytes=data["qoi_bytes"],audit=frame["geometry"],
                 envelope_m=np.round(frame["span_m"],3).tolist())
    stats["sections"].update(vertices=v.nbytes,triangles=t.nbytes,**data["qoi_bytes"])
    if data["version"] == 3:
        iv, it = frame["intact_vertices"], frame["intact_triangles"]
        stats.update(intact_verts=len(iv), intact_tris=len(it))
        stats["sections"].update(intact_counts=8, intact_vertices=iv.nbytes, intact_triangles=it.nbytes)
    if sum(stats["sections"].values()) != stats["vxm_bytes"] or stats["pivot_error_m"]:
        raise ValueError("Invalid VXM2 geometry accounting")
    v[:,:3] = ((v[:,:3]-stats["turret_pivot_cells"])*stats["mm"]/(1000*stats["scale_m"])
               + stats["turret_pivot_glb"])
    shield = fx.unpack(fx.OUTPUT.read_bytes())[4:] if np.any(t["f"] & ENERGY_SHIELD_FLAG) else []
    print(folder.name,len(t),stats["audit"],flush=True)
    for name, direction in [("front",(.68,.42,.80)), ("rear",(-.63,.32,-.86))]:
        render(v,t,data["maps"],shield,fx.PROOF/f"{folder.name}-{name}.png",direction)
    def digest(file):
        return hashlib.sha256(file.read_bytes()).hexdigest()
    provenance = dict(vxm_sha256=digest(vxm),body_sha256=digest(folder/"body.json"),
                      control_sha256=digest(folder/"stats.json"))
    (folder/"model.glb").write_bytes(glb(v,t,data["maps"],shield,stats,provenance))
