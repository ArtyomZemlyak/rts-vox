"""Phase 10B. Dry-run full BC/VXM2 and GLB round trips unless --finish is set."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import foundry_fleet as fleet
import pack_fleet_vpak as pack
from aaa_fleet_p10a import ROOT, assemble, check_glb, digest
from vxm2_to_foundry import FOUNDRY, read_frames, visual_stats

PROOF = ROOT/"phase10b-fleet-titans"
UNITS = {
    "Commander": ("Commander", "Flagship command mech", 19,
        "b1bdf8fb29b64c131e28694d3f012395fc77820d97de1ca7d82c9228259dd739"),
    "Spider": ("Spider", "Heavy beam spider", 25,
        "2877325e333aa8f9efbcbfc1394053215309c5f552e044b669576f1b07a8f261"),
    "Walker04": ("Walker04", "Шагоход Т4", 31,
        "ccc0dff29463c1650fe65f8f09ea9ff7f998c65f7e888b16c5a14128ad2dd746"),
}
PHYSICS = {"Commander":(200,22114), "Spider":(200,52166), "Walker04":(500,23771)}
VIEWS = {
    "Commander": ((1,.38,.68),(-1,.52,-.72),(44,38,41,4.1)),
    "Spider": ((.92,.56,1),(-.89,.69,-1),(54,33,57,6.1)),
    "Walker04": ((1,.39,.79),(-.91,.54,-1),(46,27,43,4.5)),
}
COUNTS = ("sliced_verts","sliced_tris","intact_verts","intact_tris")


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    fleet.validate_body_json(body,expected_kind=kind)
    if (digest(raw)!=UNITS[kind][3] or len(body["frames"])!=UNITS[kind][2]
            or body["mm"]!=PHYSICS[kind][0]):
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def check_budget(totals,size=None):
    if any(not 0<totals[key]<750_000 for key in COUNTS):
        raise ValueError(f"Engine mesh budget exceeded: {totals}")
    if size is not None and not 0<size<64*1024**2:
        raise ValueError(f"Engine byte budget exceeded: {size}")
    # The offline studio reader also caps each aggregate sliced stream at 500k.
    if max(totals[k] for k in COUNTS)>=500_000 or (size is not None and size>=55*1024**2):
        raise ValueError(f"Studio budget exceeded: {totals}, {size} bytes")


def verify_binary(kind,body,raw,totals):
    check_budget(totals,len(raw))
    if raw[:5]!=b"VXM2\x03" or int.from_bytes(raw[6:8],"little")!=body["mm"] or raw[8]!=body["split"]:
        raise ValueError("Invalid v3 header")
    frames = read_frames(raw,expected_frames=UNITS[kind][2])
    for i,(frame,src) in enumerate(zip(frames,body["frames"],strict=True)):
        if (frame["dims"]!=src["size"] or frame["grid"]!=bytes.fromhex(src["cells"])
                or set(frame["flags"])!=set(frame["intact_flags"])):
            raise ValueError(f"{kind}: frame {i} readback failed")
    for key in COUNTS:
        if sum(f[key] for f in frames)!=totals[key]:
            raise ValueError(f"{kind}: inconsistent {key}")


def geometry(kind, body):
    import numpy as np
    import vxm2_compile as vx
    from aaa_fleet_mesh import exterior_skin, fracture_liner
    from aaa_fleet_titans import sculpt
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
        if kind=="Spider":
            # Preserve the yaw seam even when another layer occludes it.
            v,t = exterior_skin(p,f,v,t,dims,lambda xyz: abs(xyz[1]-split)<1 if split else False)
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
    if totals["cells"]!=PHYSICS[kind][1]:
        raise ValueError(f"{kind}: changed physical volume")
    check_budget(totals)
    print(kind,len(frames),"frames",totals,flush=True)
    return frames,specs,totals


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


def build(kind,body,args):
    frames,specs,totals = geometry(kind,body)
    import aaa_bc
    import vxm2_compile as vx
    from PIL import Image
    from aaa_audit import read_vxm
    from aaa_hero_export import encode_glb, glb, render
    from aaa_fleet_titans import surfaces
    title,call,_,sha = UNITS[kind]
    maps = surfaces(kind)
    blobs = aaa_bc.encode(maps,side=2048)
    blobs["emissive"] = vx.encode_qoi(Image.fromarray(maps["emissive"]),channels=3)
    del maps
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        path = folder/"model.vxm"
        vx.write_vxm2_frames(path,body["mm"],body["split"],4.5,1,1,title,call,
                             blobs["albedo"],blobs["normal"],blobs["orm"],blobs["emissive"],
                             frames,burned_orm=blobs["burned_orm"])
        del frames,blobs
        raw = path.read_bytes()
        verify_binary(kind,body,raw,totals)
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
        doc["asset"]["generator"] = "RTS VOX / Phase 10B"
        doc["extras"].update(vxm2=stats,vxm_sha256=digest(raw),
                             body_sha256=sha,control_sha256=digest(baseline))
        asset.write_bytes(encode_glb(doc,buf))
        check_glb(asset,intact,sliced,stats)
        print(kind, len(raw), "bytes", "pivot_error_m",stats["pivot_error_m"],
              "out_of_owner",stats["audit"]["outside_owner_tris"],digest(raw),flush=True)
        if not args.finish:
            return
        PROOF.mkdir(parents=True,exist_ok=True)
        front,rear,hit = VIEWS[kind]
        damaged,_ = assemble(body,actual,"mesh",hit)
        for name,mesh,eye in (("front",intact,front),("rear",intact,rear),("damage",damaged,front)):
            render(*mesh,maps,[],PROOF/f"{kind}-{name}.png",eye,studio=True)
        target = FOUNDRY/kind
        frozen(kind)
        for name in ("model.vxm","stats.json","model.glb"):
            fleet._write_file_atomic(target/name,(folder/name).read_bytes())
        visual_stats(target,raw,require_binding=True)


def inventory():
    keys = pack.catalog(FOUNDRY)
    for key in keys:
        with (FOUNDRY/key/"model.vxm").open("rb") as stream:
            if stream.read(5)!=b"VXM2\x03":
                raise ValueError(f"Expected VXM2 v3 for {key}")
    units = [k for k in keys if "/" not in k]
    if len(keys)!=37 or len(units)!=35 or not UNITS.keys()<=set(units):
        raise ValueError("Incomplete fleet")
    return units


def finish():
    def run(script,*args):
        subprocess.run([sys.executable,"-B",Path(__file__).with_name(script),*args],check=True)
    inventory()
    run("foundry_fleet.py","--verify","--jobs","2")
    pack.build()
    run("pack_fleet_vpak.py","--verify")
    run("test_aaa_fleet_p10b.py","-v")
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
    if count!=37:
        raise ValueError(f"Showcase contains {count} embedded GLBs")
    print("35 units, 37 VXM2 v3 entries, 0 VXM1, 37 showcase models",flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--finish",action="store_true",help="Publish all three, render and verify the fleet")
    mode.add_argument("--measure","--dry-run",action="store_true",help="Temporary round trip (default)")
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    if args.finish and args.units!=list(UNITS):
        parser.error("--finish requires the complete wave")
    if set(args.units)-UNITS.keys():
        parser.error("Unknown titan")
    for var in ("OPENBLAS_NUM_THREADS","OMP_NUM_THREADS","MKL_NUM_THREADS"):
        os.environ[var] = "2"
    bodies = {kind:frozen(kind) for kind in args.units}
    for kind,body in bodies.items():
        build(kind,body,args)
    if args.finish:
        finish()


if __name__=="__main__":
    main()
