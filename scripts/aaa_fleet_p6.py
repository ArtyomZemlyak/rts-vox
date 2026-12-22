"""Build the four Phase 6 frontline assets with the asset-tools Python environment.

--study previews the unsliced control mesh. --measure checks CSR ownership without
encoding. With neither flag, publish only after decoding the serialized candidate.
"""
import argparse
import hashlib
import json
import struct
from pathlib import Path
import tempfile

import numpy as np
from PIL import Image

import aaa_bc
from aaa_audit import read_vxm
from aaa_fleet_mesh import FleetMesh, fracture_liner, exterior_skin
from aaa_fleet_surface import materials, LIBRARY
from aaa_hero_export import glb, render
import hero_fx_pack as fx
import vxm2_compile as vx
from vxm2_to_foundry import FOUNDRY, visual_stats

ROOT = fx.PROOF.parent
PROOF = ROOT/"phase6-fleet-remaster"
UNITS = {
    "EidolonTank": ("T-3000 NIMBUS-H","Tactical hover tank", (34,13,26),8,
                    "709172d9f27660a406b05e5beb25e5cfd7001900452495c8d4715b453940601b"),
    "Tank": ("T1 Main Battle Tank","Tactical armour",(32,16,16),10,
             "4bf046b90556a66241c6f6eaa23c4d381c80e8e3105f4503fa87d195288ffa7a"),
    "Base": ("T1 Command Citadel","Command hub",(40,30,40),0,
             "374cb01af653080112590655570d71a76c3a1fdf6f13619685a4f113e27d3b02"),
    "Artillery": ("T1 Siege Rail-Howitzer","Self-propelled artillery",(32,15,16),9,
                  "c28881eda9a9f048437195448aa1130d6bb944301f45f663c1fe48114dd33789"),
}


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def published_maps(kind):
    """Reuse an already bound BC set for geometry-only iterations."""
    folder = FOUNDRY/kind
    data = (folder/"model.vxm").read_bytes()
    stats = visual_stats(folder,data,require_binding=True)
    if stats["tex_size"]!=2048 or data[4]!=3:
        raise ValueError("Expected a published 2K v3 package")
    offset = 22
    for _ in range(2):
        offset += 1+data[offset]
    blobs = {}
    for key in ("albedo","normal","orm","emissive","burned_orm"):
        size, = struct.unpack_from("<I",data,offset)
        offset += 4
        blobs[key] = data[offset:offset+size]
        offset += size
    return blobs


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    _,_,dims,split,sha = UNITS[kind]
    if (digest(raw)!=sha or len(body["frames"])!=1 or body["mm"]!=200 or
            body["split"]!=split or tuple(body["frames"][0]["size"])!=dims):
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def sculpt(kind):
    m = FleetMesh()
    if kind=="EidolonTank":
        import aaa_fleet_hover
        aaa_fleet_hover.build(m)
    elif kind=="Base":
        import aaa_fleet_citadel
        aaa_fleet_citadel.build(m)
    else:
        import aaa_fleet_tracked
        aaa_fleet_tracked.build(m,kind=="Artillery")
    return m


def metres(v,dims,pitch=.2):
    out = v.copy()
    out[:,:3] = (out[:,:3]-[dims[0]/2,0,dims[2]/2])*pitch
    return out


def proofs(kind, v, t, maps, proof):
    shield = fx.unpack(fx.OUTPUT.read_bytes())[4:] if np.any(t["f"]&2) else []
    proof.mkdir(exist_ok=True,parents=True)
    pitch = .63 if kind=="Base" else .42
    for name,direction in [("front",(.63,pitch,.89)),("rear",(-.73,pitch,-.83))]:
        render(v,t,maps,shield,proof/f"{kind}-{name}.preview.jpg",direction)
    return shield


def build(kind,args):
    body = frozen(kind)
    compile_asset(kind,args,body,UNITS[kind],sculpt(kind),materials,proofs)


def compile_asset(kind,args,body,spec,mesh,make_maps,make_proofs,*,compact=False,recesses=None,
                  damage_proof=None):
    """Shared frozen-grid compiler for both frontline waves."""
    title,call,dims,split,sha = spec
    mm = body["mm"]
    pitch = mm/1000
    frame = body["frames"][0]
    grid = np.frombuffer(bytes.fromhex(frame["cells"]),"u1").reshape(dims[::-1]).T
    p,n,uv,tan,f,layers,flags = mesh.arrays(dims,split)
    block = vx.intact_block(p,n,uv,tan,f,flags,dims,split)
    iv,it,_ = vx.read_intact(block,0,dims,split)
    print(kind,"intact",len(it),"shield",np.count_nonzero(it["f"]&2),flush=True)
    if args.study:
        make_proofs(kind,metres(iv,dims,pitch),it,make_maps(kind,args.library),args.proof)
        return
    occ,_,v,t = vx.voxelize_and_assign(p,n,uv,tan,f,layers,flags,dims,split,fixed_grid=grid!=0)
    if recesses:
        v,t = exterior_skin(p,f,v,t,dims,recesses)
    cut_count = len(t)
    v,t = fracture_liner(occ,grid,p,f,uv,flags,split,v,t,compact=compact)
    cells = [(int(x),int(y),int(z),int(grid[x,y,z])) for x,y,z in occ]
    audit = vx.audit_geometry(dims,split,cells,v,t)
    if any(audit[k] for k in ("outside_owner_tris","wrong_layer_tris","cross_turret_y_tris",
                              "degenerate_tris","max_outside_owner_cells")):
        raise ValueError(audit)
    print(kind,"sliced",len(t),"cut",cut_count,"verts",len(v),"ratio",round(len(t)/len(it),3),"shield",audit["energy_shield_tris"],
          "team",audit["team_tint_tris"],flush=True)
    if args.measure:
        return
    if args.reuse_maps:
        blobs = published_maps(kind)
    else:
        maps = make_maps(kind,args.library)
        blobs = aaa_bc.encode(maps)
        blobs["emissive"] = vx.encode_qoi(Image.fromarray(maps["emissive"]),channels=3)
        del maps
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        path = folder/"model.vxm"
        vx.write_vxm2(path,mm,split,4.5,1,1,title,call,blobs["albedo"],blobs["normal"],
                      blobs["orm"],blobs["emissive"],dims,cells,v,t,
                      burned_orm=blobs["burned_orm"],intact=block)
        data = read_vxm(path,include_mesh=True)
        a = data["frames"][0]
        if a["grid"].tobytes()!=grid.T.tobytes() or a["used"]!=len(v) or a["triangles"]!=len(t):
            raise ValueError("Body or mesh readback mismatch")
        if set(a["mesh_triangles"]["f"])!=set(it["f"]):
            raise ValueError("Material absent from damage mesh")
        sizes = {k:s for k,(_,s) in aaa_bc.profile(2048).items()}
        mip = {k:aaa_bc.mip_bytes(s) for k,s in sizes.items()}
        mip["emissive"] = 4*((4*256**2-1)//3)
        sizes["emissive"] = 256
        sections = dict(header=57+len(title.encode())+len(call.encode()),cells=5*len(cells),
                        vertices=48*len(v),triangles=16*len(t),**data["qoi_bytes"])
        pivot = [0,split*pitch,0]
        stats = dict(kind=kind,format="VXM2",title=title,callsign=call,mm=mm,dims=list(dims),
                     scale_m=1.,turret_y=split,turret_pivot_cells=[dims[0]/2,split,dims[2]/2],
                     turret_pivot_glb=pivot,cells=len(cells),core=body["core"],fuel=body["fuel"],
                     roles={role:int(((grid&15)==i).sum()) for i,role in
                            enumerate(("armour","core","engine","weapon","sensor"),1)},
                     barrels=frame["barrels"],input_tris=len(f),sliced_verts=len(v),sliced_tris=len(t),
                     liner_tris=len(t)-cut_count,intact_shield_tris=int(np.count_nonzero(it["f"]&2)),
                     audit=a["geometry"],tex_size=2048,emissive_strength=4.5,roughness_scale=1.,
                     metallic_scale=1.,texture_bytes=data["qoi_bytes"],sections=sections,
                     map_sizes=sizes,mip_bytes=mip,vxm_bytes=path.stat().st_size,
                     decoded_bytes={k:s*s*(4 if k=="emissive" else 1) for k,s in sizes.items()},
                     envelope_m=np.round(np.ptp(iv[:,:3].astype(float),axis=0)*pitch,4).tolist())
        vx.intact_stats(stats,block)
        intact = metres(a["intact_vertices"],dims,pitch),a["intact_triangles"]
        shield = make_proofs(kind,*intact,data["maps"],args.proof)
        if damage_proof:
            damage_proof(kind,a,data["maps"],shield,args.proof)
        else:
            render(metres(a["mesh_vertices"],dims,pitch),a["mesh_triangles"],data["maps"],shield,
                   args.proof/f"{kind}-damage.preview.jpg",(.63,.51,.89))
        # Measure the actual serialized GLB bearing before sealing its provenance.
        from aaa_hero_export import encode_glb
        from aaa_audit import glb_chunks
        asset = folder/"model.glb"
        asset.write_bytes(glb(metres(a["mesh_vertices"],dims,pitch),a["mesh_triangles"],
                              data["maps"],shield,stats,{},intact=intact))
        pos,_,_,_,indices,groups,bits,bearing = vx.load_glb_merged(asset)
        order = np.argsort(it["l"]*4+it["f"],kind="stable")
        np.testing.assert_allclose(pos[indices],intact[0][it["v"][order],:3],atol=1e-6)
        np.testing.assert_array_equal(bits,it["f"][order])
        np.testing.assert_array_equal(groups,it["l"][order])
        if not split and bearing is not None:
            raise ValueError("Unexpected turret on static structure")
        error = np.linalg.norm(np.asarray(bearing if split else [0,0,0])-pivot)
        stats["pivot_error_m"] = round(float(error),6)
        if stats["pivot_error_m"] or sum(sections.values())!=stats["vxm_bytes"]:
            raise ValueError("Pivot or section accounting mismatch")
        baseline = json.dumps(stats,indent=2,allow_nan=False).encode()+b"\n"
        doc,binary = glb_chunks(asset)
        doc["extras"].update(vxm2=stats,vxm_sha256=digest(path.read_bytes()),
                             body_sha256=sha,control_sha256=digest(baseline))
        asset.write_bytes(encode_glb(doc,binary))
        target = FOUNDRY/kind
        (folder/"stats.json").write_bytes(baseline)
        if digest((target/"body.json").read_bytes())!=sha:
            raise ValueError("Physics changed during compilation")
        for name in ("model.vxm","stats.json","model.glb"):
            (target/name).write_bytes((folder/name).read_bytes())
        visual_stats(target,path.read_bytes(),require_binding=True)
        print(kind,path.stat().st_size,digest(path.read_bytes()),flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--study",action="store_true")
    mode.add_argument("--measure",action="store_true")
    mode.add_argument("--reuse-maps",action="store_true",help="Rebuild geometry with the verified published texture blobs")
    parser.add_argument("--proof",type=Path,default=PROOF)
    parser.add_argument("--library",type=Path,default=LIBRARY)
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    for kind in args.units:
        build(kind,args)


if __name__=="__main__":
    main()
