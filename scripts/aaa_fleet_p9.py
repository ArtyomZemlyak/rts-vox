"""Wave 4 strategic and experimental vehicles. --finish publishes and checks the fleet."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

import hero_fx_pack as fx
import vxm2_compile as vx
from aaa_fleet_breach import impact
from aaa_fleet_mesh import FleetMesh
from aaa_fleet_p6 import ROOT, compile_asset, digest, metres
from aaa_fleet_surface import FINISH, LIBRARY, materials, source
from aaa_hero_export import render
from vxm2_to_foundry import FOUNDRY

PROOF = ROOT/"phase9-fleet-wave4"
UNITS = {
    "KilFactoryT4": ("Kil T4", "Experimental megafactory", (80,55,60), 0,
        "0f1c655a4a062b4e3e130086387d8f3b430b0f2e5496523c424257483e49a1f3"),
    "ArtilleryT2": ("Grom T2", "Mobile siege howitzer", (46,23,24), 10,
        "7a4b9399835cd16940de84596d7dfc2bcdf40da2655a302e1755ba1804a4d6a8"),
    "ArtilleryTurretT2": ("Redoubt T2", "Fortified siege battery", (44,27,27), 9,
        "88014a2b1a4c650b0b4e594aeb92746473293840f9805ad51694909b789c39fe"),
    "NuclearSilo": ("Rift", "Strategic launch silo", (46,52,46), 0,
        "4c41fb3fca5e1e97e0b117bbffe1968e8a8f47cc587b8ee815c739f8a14bc9aa"),
    "RazlomT3": ("Razlom T3", "Tectonic emitter", (37,22,45), 6,
        "34819cbb0db6f13ecb74fd8adc2c8069b5708feb4be3d5c2fcb716e611719746"),
    "KupelT4": ("Kupel T4", "Resonance citadel", (76,58,68), 0,
        "d963eeb917897ae4986455edbc07917ccc14853b1cf7f4ed3c6bcda5a7f03043"),
    "PryahaT4": ("Pryaha T4", "Plasma weaver", (56,50,84), 0,
        "ee94007b142c33cb7181d258eec4996ae00ddc18ea9464cfa495a91bf9792e28"),
}
PITCH = dict(zip(UNITS,(400,200,200,200,300,200,200)))
COUNTS = dict(zip(UNITS,(63069,9343,11539,21171,4086,40511,36025)))
VIEWS = {
    "KilFactoryT4": ((-1,.43,.66),(.69,.66,-1),(23,26,56,11)),
    "ArtilleryT2": ((.64,.42,1),(-.58,.51,-1),(30,16,16,4.8)),
    "ArtilleryTurretT2": ((.81,.41,1),(-.54,.59,-1),(34,18,18,5.5)),
    "NuclearSilo": ((1,.54,.39),(-.78,.65,-1),(38,12,33,7)),
    "RazlomT3": ((1,.49,.58),(-.87,.67,-1),(29,14,32,4.7)),
    "KupelT4": ((.74,.44,1),(-1,.62,-.52),(50,37,48,8)),
    "PryahaT4": ((.87,.48,1),(-1,.61,-.68),(38,28,64,7)),
}
PAINT = {
    "KilFactoryT4": ("K4",(126,151,172),(42,57,79)),
    "ArtilleryT2": ("62",(152,135,105),(70,68,61)),
    "ArtilleryTurretT2": ("B2",(140,145,133),(58,67,66)),
    "NuclearSilo": ("R7",(157,154,143),(56,65,73)),
    "RazlomT3": ("R3",(135,154,167),(47,58,73)),
    "KupelT4": ("K9",(181,189,182),(40,71,81)),
    "PryahaT4": ("P4",(148,165,190),(49,55,82)),
}


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    title,call,dims,split,sha = UNITS[kind]
    vx._validate_label(title,"title")
    vx._validate_label(call,"callsign")
    frame, = body["frames"]
    cells = np.frombuffer(bytes.fromhex(frame["cells"]),"u1").reshape(dims[::-1])
    if (digest(raw)!=sha or body["kind"]!=kind or tuple(frame["size"])!=dims
            or body["split"]!=split or body["mm"]!=PITCH[kind]
            or np.count_nonzero(cells)!=COUNTS[kind]):
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def surfaces(kind,library):
    code,paint,dark = PAINT[kind]
    sheet = fx.PROOF/"nanobanana/t3000_trim_sheet.jpg"
    relief = {k:source(sheet,4,i) for k,i in (("inset",6),("gun",9),("bronze",14))}
    finish = dict(plate=(*paint,124,138),dark=(*dark,145,142),mark=(*dark,151,107),
                  slab=(181,171,150,206,17),steel=(172,182,189,88,212),
                  bronze=(206,109,48,112,180))
    if kind=="NuclearSilo":
        finish.update(bronze=(250,187,31,124,85),rubber=(18,21,24,173,43))
    maps = materials(kind,library,finish=finish,code=code,seed=901+list(UNITS).index(kind),
                     trim=relief)
    # Pitting follows the relief and old coating. Exposed steel stays bright while
    # verdigris in the copper recesses is rough and less conductive.
    for name in ("plate","bronze","slab","gun"):
        y,x = divmod(list(FINISH).index(name),4)
        section = np.s_[512*y:512*(y+1),512*x:512*(x+1)]
        rgb,orm = maps["albedo"][section],maps["orm"][section]
        low = np.clip((224.-orm[...,0])/45,0,1)
        if name=="bronze" and kind=="KupelT4":
            low = np.clip(low+(relief[name]-.5)*.8,0,1)
            rgb[:] = rgb*(1-low[...,None])+low[...,None]*[52,132,123]
            orm[...,2] = orm[...,2]*(1-.7*low)
        else:
            rgb[:] = np.clip(rgb-low[...,None]*[19,25,30],0,255)
        orm[...,1] = np.clip(orm[...,1]+low*35,0,255)
    return maps


def sculpt(kind):
    from aaa_fleet_strategic import howitzer, bastion, silo, razlom
    from aaa_fleet_t4 import factory, kupel, pryaha
    mesh = FleetMesh()
    builders = dict(KilFactoryT4=factory,ArtilleryT2=howitzer,ArtilleryTurretT2=bastion,
                    NuclearSilo=silo,RazlomT3=razlom,KupelT4=kupel,PryahaT4=pryaha)
    builders[kind](mesh)
    return mesh


def proofs(kind,v,t,maps,proof):
    proof.mkdir(exist_ok=True,parents=True)
    shield = fx.unpack(fx.OUTPUT.read_bytes())[4:] if np.any(t["f"]&2) else []
    for name,direction in zip(("front","rear"),VIEWS[kind]):
        render(v,t,maps,shield,proof/f"{kind}-{name}.png",direction,studio=True)
    return shield


def damage(kind,frame,maps,shield,proof):
    front,_,hit = VIEWS[kind]
    v,t = impact(frame,hit)
    render(metres(v,UNITS[kind][2],PITCH[kind]/1000),t,maps,shield,
           proof/f"{kind}-damage.png",front,studio=True)


def finish():
    import pack_fleet_vpak as pack
    from aaa_fleet_p6 import UNITS as wave1
    from aaa_fleet_p7 import UNITS as wave2
    from aaa_fleet_p8 import UNITS as wave3
    from foundry_fleet import EXTERNAL_VXM2_KINDS

    def run(script,*args):
        subprocess.run([sys.executable,"-B",Path(__file__).with_name(script),*args],check=True)

    expected = [*EXTERNAL_VXM2_KINDS,*wave1,*wave2,*wave3,*UNITS]
    catalog = pack.catalog(FOUNDRY)
    if len(set(expected))!=26 or len(catalog)!=37 or not set(expected)<=set(catalog):
        raise ValueError("Expected 26 distinct remasters in the 37-entry catalog")
    for kind in UNITS:
        frozen(kind)
        for view in ("front","rear","damage"):
            for suffix in ("png","preview.jpg"):
                with Image.open(PROOF/f"{kind}-{view}.{suffix}") as im:
                    im.verify()
    run("foundry_fleet.py","--verify","--jobs","2",*expected)
    pack.build()
    run("pack_fleet_vpak.py","--verify")
    run("test_aaa_fleet_p9.py","-v")
    output = ROOT/"AAA-Showcase.html"
    run("aaa_showcase_html.py","--heroes",ROOT/"v9-bespoke-armor/showcase.json",
        "--fleet","--web-root",ROOT/"astra-review/web","--out",output)
    with output.open("rb") as stream:
        count = 0
        marker = b'application/octet-stream" id="glb-'
        tail = b""
        while chunk := stream.read(1024*1024):
            chunk = tail+chunk
            count += chunk.count(marker)
            tail = chunk[1-len(marker):]
    if count!=26:
        raise ValueError(f"Showcase contains {count} embedded GLBs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    for flag in ("study","measure","reuse-maps"):
        mode.add_argument("--"+flag,action="store_true")
    parser.add_argument("--proof",type=Path,default=PROOF)
    parser.add_argument("--library",type=Path,default=LIBRARY)
    parser.add_argument("--finish",action="store_true")
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    if args.finish and (args.measure or args.study or args.units!=list(UNITS) or args.proof!=PROOF):
        parser.error("--finish requires all seven units and the default studio directory")
    bodies = {kind:frozen(kind) for kind in args.units}
    for kind,body in bodies.items():
        recesses = None
        if kind=="KilFactoryT4":
            recesses = lambda xyz: (abs(xyz[2]-30)<23)&(xyz[1]<33)
        compile_asset(kind,args,body,UNITS[kind],sculpt(kind),surfaces,proofs,
                      compact=True,recesses=recesses,damage_proof=damage)
    if args.finish:
        finish()


if __name__=="__main__":
    main()
