"""Wave 3. Compile against the shipping volumes, or use --study for design reviews."""
import argparse
import json
from pathlib import Path

import numpy as np
from PIL import Image

import fleet_pbr_pack as pbr
import hero_fx_pack as fx
from aaa_fleet_mesh import FleetMesh
from aaa_fleet_p6 import ROOT, compile_asset, digest, metres
from aaa_fleet_surface import FINISH, LIBRARY, materials, source
from aaa_hero_export import render
from vxm2_to_foundry import FOUNDRY

PROOF = ROOT/"phase8-fleet-wave3"
UNITS = {
    "PowerPlantT2": ("Helix T2", "Twin condenser station", (80,60,40), 0,
        "d10c2ae2e85c81c051baa5d052ff9471784b6778ff015da27c304b338dccc6bf"),
    "PowerPlantT3": ("Helix T3", "Fusion containment", (80,76,80), 0,
        "8dc4756b88bb3fdd2572558e279b053a39820f4145d1e9d50d660360ee2e4f3a"),
    "KilFactoryT2": ("Kil T2", "Mechanized vehicle works", (80,31,60), 0,
        "2931ab2875ba75f03208b3eaf9594975e82b055f46b85a2679624adf14709d82"),
    "KilFactoryT3": ("Kil T3", "Siege assembly citadel", (80,45,60), 0,
        "299ddc011968aa44b34337cb95603db5078472bf53c65b6e285359551dc134ba"),
    "GrebenStorage": ("Greben", "Eight-berth vault", (88,52,40), 0,
        "8aeb829a5aa04252b0b3d8d6abbd77ce0150cec34f6e889036bb36dfbf922ed8"),
    "Crawler": ("Crawler", "Deep-bore excavator", (78,27,40), 0,
        "2612729b7c9b0195ccf672292d96404b8fa003d1b5375fd06b4611f7deebb809"),
}
PITCH = dict(zip(UNITS,(300,250,400,400,400,200)))
COUNTS = dict(zip(UNITS,(21915,60634,55123,58327,64503,20820)))
# Front and reverse studio cameras, plus a demonstration impact in grid coordinates.
VIEWS = {
    "PowerPlantT2": ((.46,.42,1),(-.57,.55,-1),(60,23,30,7)),
    "PowerPlantT3": ((.39,.51,1),(-.69,.67,-1),(40,32,63,10)),
    "KilFactoryT2": ((-1,.35,.65),(.7,.57,-1),(24,17,55,10)),
    "KilFactoryT3": ((-1,.38,.72),(.67,.58,-1),(28,23,55,12)),
    "GrebenStorage": ((-.75,.56,1),(.64,.62,-1),(49,29,37,11)),
    "Crawler": ((.69,.43,1),(-.56,.54,-1),(49,7,36,6)),
}
PAINT = {
    "PowerPlantT2": ("02",(133,159,158),(49,74,83)),
    "PowerPlantT3": ("03",(173,183,187),(48,62,82)),
    "KilFactoryT2": ("K2",(147,155,157),(55,78,94)),
    "KilFactoryT3": ("K3",(115,137,156),(43,57,79)),
    "GrebenStorage": ("08",(143,159,155),(57,76,84)),
    "Crawler": ("41",(211,143,53),(64,68,66)),
}


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    _,_,dims,split,sha = UNITS[kind]
    frame, = body["frames"]
    if (digest(raw)!=sha or body["kind"]!=kind or tuple(frame["size"])!=dims or
            body["split"]!=split or body["mm"]!=PITCH[kind] or
            np.count_nonzero(np.frombuffer(bytes.fromhex(frame["cells"]),"u1"))!=COUNTS[kind]):
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def surfaces(kind,library):
    code,paint,dark = PAINT[kind]
    trim = fx.PROOF/"nanobanana/t3000_trim_sheet.jpg"
    relief = {k:source(trim,4,i) for k,i in (("inset",6),("gun",9),("bronze",14))}
    finish = dict(plate=(*paint,124,134),dark=(*dark,141,153),mark=(*dark,144,107),
                  slab=(175,167,147,202,18),bronze=(225,115,37,104,161),
                  steel=(161,171,174,88,209))
    if kind=="Crawler":
        finish.update(slab=(185,173,140,132,103),rubber=(55,47,37,181,24))
    maps = materials(kind,library,finish=finish,code=code,seed=801+list(UNITS).index(kind),trim=relief)
    # Overlay registered ambientCG detail on the Nano Banana wear and stamped fittings.
    entries,_ = pbr.sources()
    for name,i in (("plate",5),("slab",4 if kind=="Crawler" else 9),("steel",2),
                   ("rubber",6),("gun",1)):
        scan = pbr.scan(entries[i],pbr.codec.CACHE,True)
        y,x = divmod(list(FINISH).index(name),4)
        sl = np.s_[512*y:512*(y+1),512*x:512*(x+1)]
        def detail(key):
            a = scan[key]
            if a.ndim==3:
                a = a.mean(2)
            return pbr.signal(np.asarray(Image.fromarray(a).resize((512,512))))
        shade = detail("Color")
        r = detail("Roughness") if "Roughness" in scan else -shade
        rgb = maps["albedo"][sl].astype(float)
        rgb += shade[...,None]*(24 if name in ("slab","rubber") else 17)
        if kind=="Crawler" and name in ("rubber","gun"):
            rgb += np.maximum(-r,0)[...,None]*[28,15,3]
        maps["albedo"][sl] = np.clip(rgb,0,255)
        orm = maps["orm"][sl]
        orm[:,:,1] = np.clip(orm[:,:,1]+28*r,0,255)
        orm[:,:,0] = np.clip(orm[:,:,0]+25*np.minimum(shade,0),0,255)
        n = maps["normal"][sl].astype(float)/127.5-1
        bump = scan["NormalGL"].reshape(512,2,512,2,3).mean((1,3))*2-1
        n[:,:,:2] += bump[:,:,:2]*.64
        n /= np.linalg.norm(n,axis=2,keepdims=True)
        maps["normal"][sl] = np.clip(128+127*n,0,255)
    return maps


def proofs(kind,v,t,maps,proof):
    proof.mkdir(exist_ok=True,parents=True)
    shield = fx.unpack(fx.OUTPUT.read_bytes())[4:] if np.any(t["f"]&2) else []
    for name,direction in zip(("front","rear"),VIEWS[kind]):
        render(v,t,maps,shield,proof/f"{kind}-{name}.png",direction,studio=True)
    return shield


def damage(kind,frame,maps,shield,proof):
    from aaa_fleet_breach import impact
    front,_,hit = VIEWS[kind]
    v,t = impact(frame,hit)
    render(metres(v,UNITS[kind][2],PITCH[kind]/1000),t,maps,shield,
           proof/f"{kind}-damage.png",front,studio=True)


def sculpt(kind):
    m = FleetMesh()
    if kind=="Crawler":
        from aaa_fleet_crawler import crawler
        crawler(m)
    elif kind.startswith("Power"):
        from aaa_fleet_economy import plant
        plant(m,kind.endswith("3"))
    else:
        from aaa_fleet_works import factory, greben
        if kind=="GrebenStorage":
            greben(m)
        else:
            factory(m,kind.endswith("3"))
    return m


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    for flag in ("study","measure","reuse-maps"):
        mode.add_argument("--"+flag,action="store_true")
    parser.add_argument("--proof",type=Path,default=PROOF)
    parser.add_argument("--library",type=Path,default=LIBRARY)
    parser.add_argument("--finish",action="store_true",
                        help="After a full build, verify the fleet, repack, test and assemble the showcase")
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    if args.finish and (args.measure or args.study or args.units!=list(UNITS) or args.proof!=PROOF):
        parser.error("--finish requires all six units and the default studio directory")
    for kind in args.units:
        frozen(kind)
    for kind in args.units:
        body = frozen(kind)
        recesses = None
        if kind.startswith("Kil"):
            width,height = (21,28) if kind.endswith("3") else (14,20)
            recesses = lambda xyz: (abs(xyz[2]-30)<width+1)&(xyz[1]<height+1)
        elif kind=="GrebenStorage":
            recesses = lambda xyz: (xyz[0]<22)|(abs(xyz[2]-20)<3)
        compile_asset(kind,args,body,UNITS[kind],sculpt(kind),surfaces,proofs,
                      compact=True,recesses=recesses,damage_proof=damage)
    if args.finish:
        finish()


def finish():
    """Run the same tools as standalone invocations, with the current asset interpreter."""
    import subprocess
    import sys
    import pack_fleet_vpak as pack
    from aaa_fleet_p6 import UNITS as wave1
    from aaa_fleet_p7 import UNITS as wave2
    from foundry_fleet import EXTERNAL_VXM2_KINDS

    def run(script,*args):
        subprocess.run([sys.executable,"-B",Path(__file__).with_name(script),*args],check=True)

    expected = [*EXTERNAL_VXM2_KINDS,*wave1,*wave2,*UNITS]
    if len(set(expected))!=19:
        raise ValueError("Expected 19 distinct published VXM2 units")
    for kind in UNITS:
        frozen(kind)
        for view in ("front","rear","damage"):
            for suffix in ("png","preview.jpg"):
                path = PROOF/f"{kind}-{view}.{suffix}"
                with Image.open(path) as im:
                    im.verify()
    run("foundry_fleet.py","--verify","--jobs","2",*expected)
    pack.build()
    run("pack_fleet_vpak.py","--verify")
    run("test_aaa_fleet_p8.py","-v")
    run("aaa_showcase_html.py","--heroes",ROOT/"v9-bespoke-armor/showcase.json",
        "--fleet","--web-root",ROOT/"astra-review/web","--out",ROOT/"AAA-Showcase.html")


if __name__=="__main__":
    main()
