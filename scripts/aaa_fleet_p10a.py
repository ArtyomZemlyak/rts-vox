"""Phase 10A. --measure audits frozen geometry, --finish publishes the entire wave."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import foundry_fleet as fleet
import pack_fleet_vpak as pack
from vxm2_to_foundry import FOUNDRY, visual_stats

ROOT = Path("D:/rts-vox-aaa-20261219")
PROOF = ROOT/"phase10a-fleet-wave5"
UNITS = {
    "SkobaDrone": ("Skoba · Open", "Utility drone", 1,
        "50821632c166388b6ce6a94a66de56fae33fa56ee4a3f37fdc26d73facf819af"),
    "SkobaDrone/cargo": ("Skoba · Cargo", "Secured freight", 1,
        "323ea822b9c1db15115ff9da85a767c17ab58dac63677fce0673b5a320c52715"),
    "SkobaDrone/compact": ("Skoba · Compact", "Folded grippers", 1,
        "99628238115ecb7aa0eb149efb2c1e3b1933e0fd250ffa0333af5d45e1ec61cb"),
    "ArtilleryTurretT3": ("Redoubt T3", "Heavy siege battery", 2,
        "dd8dfa4405eee566700380a7443afcff7bd0240ab0d11998d8991c0f2d1b286a"),
    "Fumarole": ("Fumarole", "Thermal siege vehicle", 2,
        "888f75668cfeb8651feae158d672519fc7f1fac2a93506c978763c347fe594c4"),
    "Meridian": ("Meridian", "Tactical rover", 5,
        "21275d03f261b52a4e9ec6e5cc6d6ddf3a94205595f5ed5a8a857c5933cd1141"),
    "Iris": ("Iris", "Optical beam walker", 13,
        "23adccfa0a5dc9a47c36adadf5769488d12cf14bfdd6d9dceb1f28d297601854"),
    "Strider": ("Strider T1", "Autocannon walker", 13,
        "da2db4c1ef89e48cab07cdac9430e422ab08327e5a15e016f6edd133e8087aaf"),
}
VIEWS = {
    "SkobaDrone": ((-.78,.63,1),(.85,.36,-1),(20,3,13,2.4)),
    "SkobaDrone/cargo": ((-.72,.29,1),(.68,.57,-1),(20,3,13,2.4)),
    "SkobaDrone/compact": ((-.75,.65,1),(.72,.42,-1),(20,3,11,2.2)),
    "ArtilleryTurretT3": ((.94,.5,1),(-.74,.61,-1),(50,11,27,5.4)),
    "Fumarole": ((.82,.52,1),(-.93,.62,-1),(41,13,22,4.6)),
    "Meridian": ((.82,.45,1),(-.67,.57,-1),(29,13,20,4.2)),
    "Iris": ((1,.38,.76),(-.79,.56,-1),(26,22,30,4.9)),
    "Strider": ((.94,.35,.76),(-.86,.48,-1),(12,19,12,2.9)),
}
COLOURS = {
    "SkobaDrone": ("S7",(144,166,183),(42,58,74),(210,219,218),(238,149,27)),
    "ArtilleryTurretT3": ("B3",(125,137,132),(58,74,79),(176,171,153),(193,110,58)),
    "Fumarole": ("F9",(58,61,72),(40,43,51),(119,114,111),(185,85,32)),
    "Meridian": ("M4",(181,189,193),(51,63,82),(222,219,201),(232,120,41)),
    "Iris": ("I3",(61,69,93),(39,45,63),(150,168,190),(110,107,150)),
    "Strider": ("01",(112,122,77),(64,74,53),(154,157,122),(199,129,46)),
}


def stem(kind):
    return kind.replace("/", "-")


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    fleet.validate_body_json(body, expected_kind=kind.partition("/")[0])
    if digest(raw)!=UNITS[kind][3] or len(body["frames"])!=UNITS[kind][2] or body["mm"]!=200:
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def surfaces(kind):
    import numpy as np
    from aaa_fleet_surface import FINISH, materials
    base = kind.partition("/")[0]
    code, plate, dark, slab, accent = COLOURS[base]
    finish = dict(plate=(*plate,111,156), dark=(*dark,141,148), mark=(*dark,136,119),
                  slab=(*slab,195,32) if base=="ArtilleryTurretT3" else (*slab,118,99),
                  gun=(78,86,98,112,185), steel=(169,182,193,85,214),
                  bronze=(*accent,114,147), well=(35,41,49,164,101))
    if base=="Iris":
        finish["red"] = (144,67,228,48,98)
    maps = materials(base,finish=finish,code=code,seed=1001+list(COLOURS).index(base))
    if base=="Iris":
        maps["emissive"][:64,192:] = (142,42,255)
    for name in ("plate","gun","steel","bronze","slab"):
        y,x = divmod(list(FINISH).index(name),4)
        section = np.s_[512*y:512*(y+1),512*x:512*(x+1)]
        rgb,orm = maps["albedo"][section],maps["orm"][section]
        dirt = np.clip((229.-orm[...,0])/45,0,1)
        soot = [22,37,48] if base=="Fumarole" else [16,20,24]
        brush = 3.5*np.sin(np.arange(512)[:,None]*2.37) if name=="steel" else 0
        rgb[:] = np.clip(rgb-dirt[...,None]*soot+np.asarray(brush)[...,None],0,255)
        orm[...,1] = np.clip(orm[...,1]+dirt*39,0,255)
    return maps


def geometry(kind, body):
    import numpy as np
    import vxm2_compile as vx
    from aaa_fleet_mesh import exterior_skin, fracture_liner
    from aaa_fleet_multiframe import sculpt
    frames, specs = [], []
    for i, arrays in enumerate(sculpt(kind,body)):
        p,n,uv,tan,f,layers,flags = arrays
        physical = body["frames"][i]
        dims = tuple(physical["size"])
        split = 0 if i else body["split"]
        grid = np.frombuffer(bytes.fromhex(physical["cells"]),"u1").reshape(dims[::-1]).T
        block = vx.intact_block(p,n,uv,tan,f,flags,dims,split)
        iv,it,_ = vx.read_intact(block,0,dims,split)
        occ,_,v,t = vx.voxelize_and_assign(*arrays,dims,split,fixed_grid=grid!=0)
        if kind=="Fumarole":
            v,t = exterior_skin(p,f,v,t,dims,lambda xyz: xyz[1]>22)
        cut = len(t)
        v,t = fracture_liner(occ,grid,p,f,uv,flags,split,v,t,compact=True)
        cells = [(*map(int,q),int(grid[tuple(q)])) for q in occ]
        audit = vx.audit_geometry(dims,split,cells,v,t)
        if (any(audit[key] for key in ("outside_owner_tris","max_outside_owner_cells",
                "degenerate_tris","wrong_layer_tris","cross_turret_y_tris"))
                or set(it["f"])!={tri[-1] for tri in t}):
            raise ValueError(f"{kind} frame {i}: geometry or material mismatch {audit}")
        specs.append(dict(dims=list(dims),split=split,cells=len(cells),input_tris=len(f),
                          sliced_verts=len(v),sliced_tris=len(t),intact_verts=len(iv),
                          intact_tris=len(it),liner_tris=len(t)-cut,audit=audit,
                          attach=physical["attach"],barrels=physical["barrels"]))
        frames.append(vx.MeshFrame(dims,cells,v,t,block))
    totals = {key:sum(s[key] for s in specs) for key in ("cells","input_tris","intact_tris",
              "intact_verts","sliced_tris","sliced_verts","liner_tris")}
    if max(totals[key] for key in ("intact_tris","intact_verts","sliced_tris","sliced_verts"))>500000:
        raise ValueError(f"{kind} exceeds mesh budget: {totals}")
    print(kind,len(frames),"frames",totals,flush=True)
    return frames,specs,totals


def assemble(body, frames, stream, hit=None):
    """Bake the bind pose for the two GLB scenes. Preserve the root yaw group."""
    import numpy as np
    from aaa_fleet_breach import impact
    pitch = body["mm"]/1000
    x,_,z = body["frames"][0]["size"]
    center = np.array([x/2,0,z/2])*pitch
    transforms = fleet.compute_frame_transforms(body)
    vertices, triangles, errors = [], [], []
    offset = 0
    for i,(frame,(rot,trans)) in enumerate(zip(frames,transforms,strict=True)):
        if hit and i==0:
            src,idx = impact(frame,hit)
        else:
            src,idx = frame[stream+"_vertices"],frame[stream+"_triangles"]
        v,t = src.copy(),idx.copy()
        rotation = np.asarray(rot)
        v[:,:3] = (src[:,:3].astype(float)*pitch) @ rotation.T+trans-center
        for start in (3,8):
            v[:,start:start+3] = src[:,start:start+3] @ rotation.T
        t["v"] += offset
        offset += len(v)
        if i:
            a = body["frames"][i]["attach"]
            parent_r,parent_t = transforms[a["parent"]]
            joint = np.asarray(parent_r) @ (np.array(a["at"])*pitch)+parent_t
            local = rotation @ (np.array(a["pivot"])*pitch)+trans
            errors.append(float(np.linalg.norm(joint-local)))
            t["l"] = int(a["turret"])
        vertices.append(v)
        triangles.append(t)
    return (np.concatenate(vertices),np.concatenate(triangles)),max(errors,default=0.)


def statistics(kind,body,specs,totals,decoded,intact,size):
    import numpy as np
    import aaa_bc
    title,call,count,_ = UNITS[kind]
    dims,split = specs[0]["dims"],body["split"]
    pitch = body["mm"]/1000
    sizes = {k:s for k,(_,s) in aaa_bc.profile(2048).items()}
    mip = {k:aaa_bc.mip_bytes(s) for k,s in sizes.items()}
    sizes["emissive"] = 256
    mip["emissive"] = 4*((4*256**2-1)//3)
    sections = dict(header=44+len(title.encode())+len(call.encode())+13*count,
                    cells=5*totals["cells"],vertices=48*totals["sliced_verts"],
                    triangles=16*totals["sliced_tris"],intact_counts=8*count,
                    intact_vertices=48*totals["intact_verts"],intact_triangles=14*totals["intact_tris"],
                    **decoded["qoi_bytes"])
    if sum(sections.values())!=size:
        raise ValueError("Section accounting mismatch")
    audits = [frame["geometry"] for frame in decoded["frames"]]
    audit = {key:(max if key.startswith("max") else min if key.startswith("min") else sum)(
             a[key] for a in audits) for key in audits[0]}
    roles = {role:sum(int(((fr["grid"]&15)==j).sum()) for fr in decoded["frames"])
             for j,role in enumerate(("armour","core","engine","weapon","sensor"),1)}
    return dict(kind=kind,format="VXM2",version=3,title=title,callsign=call,mm=body["mm"],
                frame_count=count,frames=specs,dims=dims,turret_y=split,scale_m=1.,
                turret_pivot_cells=[dims[0]/2,split,dims[2]/2],turret_pivot_glb=[0,split*pitch,0],
                core=body["core"],fuel=body["fuel"],roles=roles,barrels=specs[0]["barrels"],
                audit=audit,tex_size=2048,emissive_strength=4.5,roughness_scale=1.,metallic_scale=1.,
                texture_bytes=decoded["qoi_bytes"],sections=sections,map_sizes=sizes,mip_bytes=mip,
                decoded_bytes={k:s*s*(4 if k=="emissive" else 1) for k,s in sizes.items()},
                envelope_m=np.round(np.ptp(intact[0][:,:3].astype(float),axis=0),4).tolist(),
                vxm_bytes=size,**totals)


def check_glb(path, intact, sliced, stats):
    import numpy as np
    from aaa_audit import glb_chunks
    from vxm2_compile import _glb_read_accessor
    doc,buf = glb_chunks(path)
    errors = []
    for scene,(v,t) in zip(doc["scenes"],(intact,sliced),strict=True):
        groups = set(zip(t["l"],t["f"]))
        for index in scene["nodes"]:
            node = doc["nodes"][index]
            layer = int(node["name"]=="turret_body")
            pivot = stats["turret_pivot_glb"] if layer else [0,0,0]
            errors.append(float(np.linalg.norm(np.array(node["translation"])-pivot)))
            for prim in doc["meshes"][node["mesh"]]["primitives"]:
                flag = int("team" in doc["materials"][prim["material"]]["name"])
                groups.remove((layer,flag))
                pos = _glb_read_accessor(doc,buf,prim["attributes"]["POSITION"])
                ids = _glb_read_accessor(doc,buf,prim["indices"]).reshape(-1,3)
                expected = t["v"][(t["l"]==layer)&(t["f"]==flag)]
                np.testing.assert_allclose(pos[ids]+node["translation"],v[expected,:3],atol=1e-6)
        if groups:
            raise ValueError("Missing GLB material or layer")
    return doc,buf,max(errors)


def build(kind,body,args):
    frames,specs,totals = geometry(kind,body)
    if args.measure:
        return
    import aaa_bc
    import vxm2_compile as vx
    from PIL import Image
    from aaa_audit import read_vxm
    from aaa_hero_export import encode_glb, glb, render
    from aaa_fleet_p6 import published_maps
    title,call,_,sha = UNITS[kind]
    if args.reuse_maps:
        blobs = published_maps(kind)
    else:
        maps = surfaces(kind)
        blobs = aaa_bc.encode(maps)
        blobs["emissive"] = vx.encode_qoi(Image.fromarray(maps["emissive"]),channels=3)
        del maps
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        path = folder/"model.vxm"
        vx.write_vxm2_frames(path,body["mm"],body["split"],4.5,1,1,title,call,
                             blobs["albedo"],blobs["normal"],blobs["orm"],blobs["emissive"],
                             frames,burned_orm=blobs["burned_orm"])
        del frames,blobs
        decoded = read_vxm(path,include_mesh=True)
        actual = decoded["frames"]
        for frame,src,spec in zip(actual,body["frames"],specs,strict=True):
            if (frame["grid"].tobytes()!=bytes.fromhex(src["cells"]) or frame["used"]!=spec["sliced_verts"]
                    or frame["triangles"]!=spec["sliced_tris"] or frame["geometry"]["max_outside_owner_cells"]
                    or frame["mixed_w"]):
                raise ValueError("Frame readback mismatch")
        intact,err = assemble(body,actual,"intact")
        sliced,_ = assemble(body,actual,"mesh")
        stats = statistics(kind,body,specs,totals,decoded,intact,path.stat().st_size)
        asset = folder/"model.glb"
        maps = decoded["maps"]
        asset.write_bytes(glb(*sliced,maps,[],stats,{},intact=intact))
        doc,buf,bearing_error = check_glb(asset,intact,sliced,stats)
        stats["pivot_error_m"] = round(max(err,bearing_error),6)
        if stats["pivot_error_m"]:
            raise ValueError("GLB pivot mismatch")
        baseline = json.dumps(stats,indent=2,allow_nan=False).encode()+b"\n"
        (folder/"stats.json").write_bytes(baseline)
        doc["asset"]["generator"] = "RTS VOX / Phase 10A"
        doc["extras"].update(vxm2=stats,vxm_sha256=digest(path.read_bytes()),
                             body_sha256=sha,control_sha256=digest(baseline))
        asset.write_bytes(encode_glb(doc,buf))
        args.proof.mkdir(parents=True,exist_ok=True)
        front,rear,hit = VIEWS[kind]
        damaged,_ = assemble(body,actual,"mesh",hit)
        for name,mesh,eye in (("front",intact,front),("rear",intact,rear),("damage",damaged,front)):
            render(*mesh,maps,[],args.proof/f"{stem(kind)}-{name}.png",eye,studio=True)
        target = FOUNDRY/kind
        frozen(kind)
        for name in ("model.vxm","stats.json","model.glb"):
            fleet._write_file_atomic(target/name,(folder/name).read_bytes())
        visual_stats(target,path.read_bytes(),require_binding=True)
        print(kind,stats["vxm_bytes"],doc["extras"]["vxm_sha256"],flush=True)


def inventory():
    formats = Counter()
    published = []
    for key in pack.catalog(FOUNDRY):
        with (FOUNDRY/key/"model.vxm").open("rb") as stream:
            head = stream.read(5)
        formats[head[:4] if head.startswith(b"VXM1") else head] += 1
        if head==b"VXM2\x03":
            published.append(key)
    if formats!={b"VXM1":3,b"VXM2\x03":34} or not set(UNITS)<=set(published):
        raise ValueError(f"Unexpected fleet contents {formats}")
    return [k for k in published if "/" not in k]


def finish():
    def run(script,*args):
        subprocess.run([sys.executable,"-B",Path(__file__).with_name(script),*args],check=True)
    published = inventory()
    run("foundry_fleet.py","--verify","--jobs","2",*published)
    pack.build()
    run("pack_fleet_vpak.py","--verify")
    run("test_aaa_fleet_p10a.py","-v")
    output = ROOT/"AAA-Showcase.html"
    run("aaa_showcase_html.py","--heroes",ROOT/"v9-bespoke-armor/showcase.json",
        "--fleet","--web-root",ROOT/"astra-review/web","--out",output)
    with output.open("rb") as stream:
        marker = b'application/octet-stream" id="glb-'
        count,tail = 0,b""
        while chunk := stream.read(1024*1024):
            chunk = tail+chunk
            count += chunk.count(marker)
            tail = chunk[1-len(marker):]
    if count!=34:
        raise ValueError(f"Showcase contains {count} embedded GLBs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--measure",action="store_true")
    mode.add_argument("--reuse-maps",action="store_true")
    parser.add_argument("--proof",type=Path,default=PROOF)
    parser.add_argument("--finish",action="store_true")
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    if args.finish and (args.measure or args.units!=list(UNITS) or args.proof!=PROOF):
        parser.error("--finish requires all eight forms and the default studio directory")
    if set(args.units)-UNITS.keys():
        parser.error("Unknown Wave 5 form")
    for var in ("OPENBLAS_NUM_THREADS","OMP_NUM_THREADS","MKL_NUM_THREADS"):
        os.environ[var] = "2"
    bodies = {kind:frozen(kind) for kind in args.units}
    for kind,body in bodies.items():
        build(kind,body,args)
    if args.finish:
        finish()


if __name__=="__main__":
    main()
