"""Evaluate lab-only grid candidates on real registered bodies, without a GPU.

Export with the studio-volume --fleet example, then run this script with
--volumes DIR --out RESULTS. With --binary, reuse a built grid-scale example.
CSV timings are paired medians; the JSON includes between-run quartiles.
"""
from __future__ import annotations

import argparse
import csv
import json
import os
import subprocess
from collections import defaultdict
from math import prod
from pathlib import Path
from statistics import median, quantiles

ROOT = Path(__file__).resolve().parents[1]
MODELS = ["Meridian","Iris","Fumarole","Tank","TurretT1","TurretT2","KilFactoryT1","KilFactoryT4","PowerPlantT2","Base"]


def prepare(volumes:Path, out:Path):
    out.mkdir(exist_ok=True,parents=True)
    records=[]
    for name in MODELS:
        meta=json.loads((volumes/f"{name}.json").read_bytes())[0]
        size=meta["size"]
        if len(size)!=3 or any(type(i) is not int or not 1<=i<=255 for i in size):
            raise ValueError(f"{name} has invalid dimensions")
        raw=(volumes/f"{name}.roles").read_bytes()[:prod(size)]
        if len(raw)!=prod(size) or 2 not in raw or sum(map(bool,raw))<129:
            raise ValueError(f"{name} has no testable physical grid")
        (out/f"{name}.roles").write_bytes(raw)
        records.append(" ".join(map(str,[name,meta["mm"],*size])))
    (out/"grids.txt").write_text("\n".join(records)+"\n",encoding="utf-8",newline="\n")


def quartiles(seq):
    low,_,high=quantiles(seq,n=4,method="inclusive")
    return [round(x,4) for x in (low,median(seq), high)]


def summarize(paths):
    rows=defaultdict(list)
    for path in paths:
        seen=set()
        with path.open(encoding="utf-8-sig",newline="") as stream:
            for record in csv.reader(stream):
                if not record: continue
                kind=record[0]
                cut={"body":4, "terrain":3, "ten_metres":1, "expand":2}[kind]
                key=tuple(record[:cut])
                if key in seen:
                    raise ValueError(f"duplicate trial {key}")
                seen.add(key)
                rows[key].append([float(x) for x in record[cut:]])
        if len(seen)!=3*len(MODELS)+11:
            raise ValueError(f"incomplete report {path}")
    if any(len(values)!=len(paths) for values in rows.values()):
        raise ValueError("unmatched trials")
    report={"runs":len(paths),"world_mm":100,
           "quantiles":[25,50,75],"bodies":[],"terrain":[],"expand_us":{}}
    ratios=[]
    for key,samples in rows.items():
        raw=list(zip(*samples,strict=True))
        if key[0]=="body":
            name,mm,block=key[1:]
            cells,full,dense,sparse,hit1,hit2,cut1,cut2=raw
            if any(len(set(xs))!=1 for xs in (cells,full,dense,sparse)):
                raise ValueError("non-repeatable occupancy")
            costs=[q/p for p,q in zip(cut1,cut2,strict=True)]
            reads=[q/p for p,q in zip(hit1,hit2,strict=True)]
            ratios.append((median(reads),median(costs)))
            report["bodies"].append({"name":name,"pitch_mm":int(mm),"edge":int(block),
                "cells":int(cells[0]),"full_blocks":int(full[0]),
                "occupancy_bytes":[int(dense[0]),int(sparse[0])],
                "read_ns":[quartiles(hit1),quartiles(hit2)],
                "edit_and_flood_us":[quartiles(cut1),quartiles(cut2)],
                "read_ratio":quartiles(reads),"edit_ratio":quartiles(costs)})
        elif key[0]=="terrain":
            a,b,c,d,e,f=raw
            report["terrain"].append({"type":key[1],"edits":int(key[2]),"bytes":[int(a[0]),int(b[0])],
                "read_ns":[quartiles(c),quartiles(d)],"edit_us":[quartiles(e),quartiles(f)]})
        elif key[0]=="expand":
            report["expand_us"][key[1]]=[quartiles(xs) for xs in raw[2:]]
        else:
            report["ten_metres"]=list(map(int,samples[0]))
    for name,seq in zip(("read","edit"),zip(*ratios,strict=True),strict=True):
        report[name+"_ratio_median"]=round(median(seq),3)
        report[name+"_ratio_range"]=[round(x,3) for x in (min(seq),max(seq))]
    return report


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--volumes",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--binary",type=Path)
    parser.add_argument("--runs",type=int,default=5,choices=range(3,31))
    args=parser.parse_args()
    out=args.out.resolve()
    prepare(args.volumes,out)
    cmd=([str(args.binary.resolve())] if args.binary else [
        "cargo","run","--locked","--offline","--quiet","-j","1","--profile","bench",
        "-p","voxel","--example","grid-scale","--"])
    paths=[]
    for i in range(args.runs):
        path=out/f"trial-{i+1:02}.csv"
        with path.open("wb") as stream:
            subprocess.run([*cmd,str(out)],check=True,cwd=ROOT,stdout=stream,
                 env={**os.environ,"RAYON_NUM_THREADS":"1","CARGO_PROFILE_BENCH_OVERFLOW_CHECKS":"true"})
        paths.append(path)
    report=summarize(paths)
    (out/"bench.json").write_text(json.dumps(report,indent=2)+"\n",encoding="utf-8")
    print({k:v for k,v in report.items() if k not in ("bodies","terrain")})


if __name__=="__main__":
    main()
