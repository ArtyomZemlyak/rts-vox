"""Phase 7 frontline wave. Build with the asset-tools Python, or use --measure / --study."""
import argparse
import json
from pathlib import Path

import numpy as np

from aaa_fleet_mesh import FleetMesh
from aaa_fleet_p6 import ROOT, compile_asset, digest
from aaa_fleet_surface import LIBRARY, materials, source
from aaa_hero_export import render
from vxm2_to_foundry import FOUNDRY
import hero_fx_pack as fx

PROOF = ROOT/"phase7-fleet-wave2"
UNITS = {
    "TurretT1": ("Kestrel T1", "Twin autocannon", (18,15,16), 7,
                 "6a878bc1605f5acc3c533c05a2dedfc384c22f5caa8f06f4968ccd6f62897a53"),
    "TurretT2": ("Bastion T2", "Quantum rail battery", (24,21,22), 9,
                 "e39ba5f87a0433317fb8b52609989fd52ed5c055a51134265d318dadc849c4de"),
    "PowerPlantT1": ("Helix T1", "Induction station", (64,36,16), 0,
                     "88f481b8b05326f11a53ae90fe714278079f6d7d7d7dee0863cb452a99cc6d89"),
    "KilFactoryT1": ("Kil T1", "Vehicle foundry", (80,26,60), 0,
                     "9b037523f723e5620bc55a61f105e9489c8f0ba1f4b598337bff28361610f7c0"),
    "LightningTank": ("Lightning T2", "Tesla assault tank", (48,31,28), 18,
                      "fcf76aba4abeefc59de09d3fcde6bb28af4d7b5305f0f72a2b4ac35d304c6afd"),
}
PITCH = dict(TurretT1=200, TurretT2=200, PowerPlantT1=250, KilFactoryT1=400, LightningTank=200)
# Serial, enamel, deep armour, cast concrete or titanium, seed.
FINISHES = {
    "TurretT1": ("12",(123,134,108),(61,75,69),(163,158,141,197,18),701),
    "TurretT2": ("24",(100,122,142),(51,65,84),(159,164,159,186,34),702),
    "PowerPlantT1": ("08",(130,152,152),(57,74,81),(166,158,140,202,18),703),
    "KilFactoryT1": ("K3",(145,154,158),(60,78,94),(166,161,146,201,17),704),
    "LightningTank": ("09",(91,115,142),(53,65,82),(163,176,183,94,189),705),
}


def frozen(kind):
    raw = (FOUNDRY/kind/"body.json").read_bytes()
    body = json.loads(raw)
    _,_,dims,split,sha = UNITS[kind]
    if (digest(raw)!=sha or body["kind"]!=kind or body["mm"]!=PITCH[kind] or
            len(body["frames"])!=1 or tuple(body["frames"][0]["size"])!=dims or
            body["split"]!=split):
        raise ValueError(f"{kind}: frozen physics changed")
    return body


def surfaces(kind,library):
    code,plate,dark,slab,seed = FINISHES[kind]
    trim = fx.PROOF/"nanobanana/t3000_trim_sheet.jpg"
    relief = {name:source(trim,4,index) for name,index in (("inset",6),("gun",9),("bronze",14))}
    finish = dict(plate=(*plate,129,145),dark=(*dark,137,159),slab=slab,
                  bronze=(206,104,48,91,197),mark=(*dark,146,108))
    return materials(kind,library,finish=finish,code=code,seed=seed,trim=relief)


def proofs(kind,v,t,maps,proof):
    shield = fx.unpack(fx.OUTPUT.read_bytes())[4:] if np.any(t["f"]&2) else []
    proof.mkdir(exist_ok=True,parents=True)
    views = {
        "PowerPlantT1": ((.38,.36,1),(-.52,.47,-1)),
        "KilFactoryT1": ((-1,.216,.44),(.82,.56,-.88)),
        "LightningTank": ((.61,.48,.96),(-.78,.53,-.94)),
    }
    for name,direction in zip(("front","rear"),views.get(kind,((.82,.47,.94),(-.73,.54,-.94)))):
        render(v,t,maps,shield,proof/f"{kind}-{name}.preview.jpg",direction)
    return shield


def sculpt(kind):
    m = FleetMesh()
    if kind.startswith("Turret"):
        from aaa_fleet_towers import tower
        tower(m,kind=="TurretT2")
    elif kind=="LightningTank":
        from aaa_fleet_lightning import lightning
        lightning(m)
    else:
        import aaa_fleet_industry as industry
        (industry.factory if kind=="KilFactoryT1" else industry.plant)(m)
    return m


# Keep all cuts in the vehicle opening, and in the tank's undercarriage,
# coil stacks and barrel where axial depth alone cannot see into the gaps.
RECESSES = {
    "KilFactoryT1": lambda xyz: (abs(xyz[2]-30)<12.6)&(xyz[1]<18.5),
    "LightningTank": lambda xyz: (xyz[1]<8.5)|(xyz[1]>22.5),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    for flag in ("study","measure","reuse-maps"):
        mode.add_argument("--"+flag,action="store_true")
    parser.add_argument("--proof",type=Path,default=PROOF)
    parser.add_argument("--library",type=Path,default=LIBRARY)
    parser.add_argument("units",nargs="*",default=list(UNITS))
    args = parser.parse_args()
    for kind in args.units:
        body = frozen(kind)
        compile_asset(kind,args,body,UNITS[kind],sculpt(kind),surfaces,proofs,
                      recesses=RECESSES.get(kind),
                      compact=kind in ("KilFactoryT1","LightningTank","PowerPlantT1"))


if __name__=="__main__":
    main()
