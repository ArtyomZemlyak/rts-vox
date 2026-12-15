"""Build the portable Voxel Studio gallery from stock grids and verified range files.

Run with Python from the repo root. Requires cargo and ffmpeg on PATH.
"""
from pathlib import Path
import base64, hashlib, json, os, re, shutil, subprocess, sys
from math import prod

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
os.chdir(ROOT)
DATA = Path("data/asset-studio")
CACHE = Path("out/gallery")
VOL = CACHE/"vol"
DOC = Path("docs/voxel-studio")
ART = CACHE/"art"
ART.mkdir(parents=True, exist_ok=True)
VOLUMES = {"Tank":"tank-t1/facets/paint", "Strider":"strider/paint", "Spider":"spider/paint",
           "KupelT4":"kupel/paint","PryahaT4":"pryaha/paint","Crawler":"crawler/nautilus",
           "TurretT1":"turrets/t1","TurretT2":"turrets/t2",
           **{f"KilFactoryT{i}":f"kil/t{i}" for i in range(1,5)}}
bundles, images = {}, {}
jobs = {}
def enc(data):
    return base64.b64encode(data).decode()

def save(name, parts, cells, paint):
    assert len(cells)==sum(prod(p["size"]) for p in parts) and max(cells)<=14
    assert len(paint)%9==0
    for part,x,y,z,side,*tile in zip(*(iter(paint),)*9):
        nx,ny,nz=parts[part]["size"]
        assert x<nx and y<ny and z<nz and side<6 and 1<=min(tile)<=max(tile)<=14
    # Fit the physical root using the renderer. Keep turntable layers
    # separate, as in the actual game. Paint-only variants reuse their mesh.
    p = parts[0]
    nx,ny,nz = p["size"]
    split = p.get("split") or ny
    p["split"] = split
    shape = bytes([nx,ny,nz,split])+bytes(map(bool,cells[:nx*ny*nz]))
    if shape not in jobs:
        jobs[shape] = name
        (VOL/(name+".grid")).write_bytes(shape)
    p["geometry"] = jobs[shape]
    # A two-byte run is sufficient even for long empty stretches.
    runs=bytearray()
    for c in cells:
        if runs and runs[-1]==c and runs[-2]<255:
            runs[-2]+=1
        else:
            runs.extend((1,c))
    bundles[name]=dict(parts=parts,cells=enc(runs),paint=enc(paint),count=len(cells)-cells.count(0))

def micro(raw,size):
    # The scanline order of RON differs from cyclic stock UV coordinates.
    nx,ny,nz=size
    buf=bytearray()
    assert len(raw)%10==0
    for i in range(0,len(raw),10):
        p=int(raw[i:i+5],16)
        f=int(raw[i+5])
        c=[int(s,16) for s in raw[i+6:i+10]]
        # x-face: (y,z) -> z + 2*(1-y). y-face: (z,x) -> x+2*z.
        # z-face: (x,y) -> x+2*(1-y).
        order=((2,0,3,1),(0,2,1,3),(2,3,0,1))[f//2]
        buf.extend([0,p%nx,p//nx%ny,p//(nx*ny),f,*(c[j] for j in order)])
    return buf

def body(name,ron,index=0):
    matches=[line for line in ron.read_text().splitlines() if 'voxels:Some("' in line]
    row=matches[index]
    size=list(map(int,re.search(r'size:\((\d+,\d+,\d+)\)',row)[1].split(',')))
    mm=re.search(r'cell_mm:Some\((\d+)\)',row)
    vol=bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"',row)[1])
    cuts=re.search(r'cuts:"([a-f0-9]+)"',row)
    ink=re.search(r'micro:"([a-f0-9]+)"',row)
    assert all(v==0 or v>>4 for v in vol),name
    save(name,[dict(size=size,mm=int(mm[1]) if mm else 100,axes=[[1,0,0],[0,1,0],[0,0,1]],origin=[0,0,0])],
         bytes(c>>4 for c in vol),micro(ink[1],size) if ink else b"")
    if cuts:
        bundles[name]["parts"][0]["cuts"]=cuts[1]

def stock():
    subprocess.run(["cargo","run","-j","2","--locked","--profile","sim-test","-p","render",
                    "--example","studio-volume","--",VOL,*VOLUMES],check=True)
    for k,path in VOLUMES.items():
        parts=json.loads((VOL/(k+".json")).read_text())
        data=(VOL/(k+".bin")).read_bytes()
        if path.startswith(("crawler/","turrets/")):
            if data != (DATA/path/"surface.bin").read_bytes():
                raise ValueError(f"{k}: simulation differs from registered artwork")
            paint=micro((DATA/path/"tiles.txt").read_text().strip(),parts[0]['size'])
        else:
            paint=(DATA/(path+".bin")).read_bytes()
        save(k,parts,data,paint)
    for i,k in enumerate(("eclipse","stvor")):
        body(k,DATA/"facets/field.ron",i)
    for i,k in enumerate(("veer","relay")):
        body(k,DATA/"raster-bodies/radial.ron",i)

def check_invalid_shapes(scene, checker):
    """Prove that a valid body cannot smuggle cuts onto air, roles or hidden faces."""
    text=scene.read_text(encoding="utf-8")
    cuts=re.search(r'cuts:"([a-f0-9]+)"',text)[1]
    nx,ny,_=map(int,re.search(r'size:\(([0-9,]+)\),core_size:',text)[1].split(','))
    voxels=bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"',text)[1])
    role=next(i for i,v in enumerate(voxels) if v and v&15!=1)
    covered=next(i for i,v in enumerate(voxels) if v&15==1 and i//nx%ny+1<ny and voxels[i+nx])
    bad=scene.with_name("invalid.ron")
    for record in (cuts[:6]+cuts, cuts[:-1], cuts[:5]+"f", f"{role:05x}1",
                   f"{covered:05x}2", f"{voxels.index(0):05x}3"):
        bad.write_text(text.replace(cuts,record),encoding="utf-8")
        result=subprocess.run([checker,bad],capture_output=True)
        if result.returncode!=1 or b"invalid authored body" not in result.stderr:
            raise ValueError("unexpected checker result for malformed cut")


DRIVES = {"kite":["--mobility","Wheels","--max-edge","52"],
          "loom":["--mobility","Walk"],
          "tide":["--mobility","Hybrid","--cell-mm","200"]}
GENERATED = ("solstice","kintsugi","orchard","observatory",*DRIVES)

def sheet(name,suffix=""):
    p = DATA/"image-units"/(name+suffix+".png")
    return p if p.exists() else p.with_suffix(".jpg")

def generated():
    exe="asset-studio-check"+(".exe" if os.name=="nt" else "")
    checker=Path(os.environ.get("CARGO_TARGET_DIR","target"))/"sim-test"/exe
    subprocess.run(["cargo","build","-j","2","--locked","--profile","sim-test","-p","sim-cli","--bin","asset-studio-check"],check=True)
    import tempfile
    src=DATA/"image-units"
    with tempfile.TemporaryDirectory(dir=CACHE) as folder:
        for name in GENERATED:
            image=sheet(name)
            from itertools import product
            for depth,voids,layers in product((False,True),repeat=3):
                key=name+("-d" if depth else "")+("-v" if voids else "")+("-l" if layers else "")
                dst=Path(folder)/key
                cmd=[sys.executable,"scripts/asset-studio.py","image-unit",image,"--profile","studio","--out",dst,"--checker",checker]
                if (src/(name+"-width.png")).is_file():
                    cmd+=["--width",src/(name+"-width.png"),"--fit-contours"]
                if name in DRIVES:
                    cmd+=["--fit-contours",*DRIVES[name]]
                if depth:cmd+=["--depth",sheet(name,"-depth")]
                if voids:cmd+=["--voids",sheet(name,"-cuts")]
                if layers:cmd+=["--layers",sheet(name,"-cuts")]
                subprocess.run(cmd,check=True)
                body(key,dst/"scene.ron")
                if key==name+"-d-v-l":
                    bundles[key]["scene"]=enc((dst/"scene.ron").read_bytes())
                if key=="orchard-d-v-l":
                    check_invalid_shapes(dst/"scene.ron",checker)
                    shutil.copyfile(dst/"scene.ron",CACHE/"example.ron")
                meta=json.loads((dst/"report.json").read_text())["bodies"][0]
                assert meta["occupied"]==bundles[key]["count"]
                shapes=meta["image_unit"]["shapes"]
                assert len(bundles[key]["parts"][0].get("cuts",""))==6*(shapes["slabs"]+shapes["wedges"])
                unit = meta["image_unit"]
                bundles[key].update(shapes=shapes,iou=unit['final_iou'],
                                    depthRemoved=sum(unit["depth"]["removed"].values()) if depth else 0,
                                    widthRemoved=unit.get("width",{}).get("removed",0),
                                    sectionRemoved=unit["section"]["carved_voxels"],
                                    removed=meta['image_unit'].get('voids',{}).get('removed',0),
                                    changed=meta['image_unit'].get('layers',{}).get('recoloured',0))
                stats = bundles[key]
                assert stats["count"] + sum(stats[k] for k in (
                    "depthRemoved", "widthRemoved", "sectionRemoved", "removed"
                )) == unit["raw_cells"], key
                if layers:
                    assert bundles[key]["parts"]==bundles[key[:-2]]["parts"], key
                    assert bundles[key]["paint"]==bundles[key[:-2]]["paint"], key
                if voids:
                    base=key.replace("-v","")
                    assert bundles[base]["count"]-bundles[key]["count"]==bundles[key]["removed"]
                    assert bundles[base]["paint"]==bundles[key]["paint"]
                    assert bundles[base]["parts"][0].get("cuts")==bundles[key]["parts"][0].get("cuts"), key

def fit():
    (VOL/"jobs.txt").write_text("\n".join(jobs.values()),encoding="ascii")
    subprocess.run(["cargo","run","-j","2","--locked","--profile","sim-test","-p","render",
                    "--example","studio-volume","--",VOL,"--facets"],check=True)
    for name in jobs.values():
        raw=(VOL/(name+".planes")).read_bytes()
        assert len(raw)%7 == 0
        bundles[name]["facets"]=enc(raw)

def art():
    sources={
        "KupelT4":"kupel/study.png","PryahaT4":"pryaha/study.png","Tank":"tank-t1/facets/art.png",
        "Strider":"strider/body-art.png","Spider":"spider/body.png","Crawler":"crawler/nautilus/study.png",
        "TurretT1":"turrets/concepts.png","kil":"kil/study.png","stvor":"stvor/concept.png",
        "eclipse":"eclipse/studies.png","veer":"raster-bodies/veer-grid-v2.png","relay":"raster-bodies/relay-grid.png",
        "map":"kamenets-km/panorama.jpg","art":"kupel/art.png","guide":"kupel/guide.png"}
    for n in GENERATED:
        for suffix in ("","-depth","-cuts","-width","-oblique"):
            p = sheet(n,suffix)
            if p.is_file():
                sources[n+suffix]=p.relative_to(DATA)
    for key,folder in (("kil","kil"),("PryahaT4","pryaha"),("Crawler","crawler/nautilus"),
                       ("TurretT1","turrets/t1"),("TurretT2","turrets/t2")):
        for label in ("guide","art"):
            sources[key+"-"+label]=folder+"/"+label+".png"
    sources["TurretT1-cuts"]="turrets/t1/cuts.png"
    sources.update({"Spider-parts":"spider/limbs.png","Spider-panels":"spider/panels.png",
                    "Strider-parts":"strider/parts-art.png","Strider-panels":"strider/panels-art.png",
                    "veer-depth":"raster-bodies/veer-depth.png","relay-depth":"raster-bodies/relay-depth.png"})
    files=[]
    for key,source in sources.items():
        dest=ART/(key+Path(source).suffix)
        shutil.copyfile(DATA/source,dest)
        files.append(dest)
    subprocess.run([sys.executable,"scripts/image-preview.py",*files,"--max-dimension","900","--quality","3"],check=True)
    for dest in files:
        images[dest.stem]="data:image/jpeg;base64,"+enc(dest.with_suffix(".preview.jpg").read_bytes())

def page():
    html=(HERE/"page.html").read_text(encoding="utf-8").replace("__STYLE__",(HERE/"style.css").read_text(encoding="utf-8"))
    code="\n".join((HERE/f).read_text(encoding="utf-8") for f in ("render.js","app.js"))
    models,sources=json.loads((CACHE/"contents.json").read_text(encoding="utf-8"))
    # Do not silently show a screenshot from a previous build of a scene.
    for name in GENERATED:
        scene=base64.b64decode(models[name+"-d-v-l"]["scene"])
        digest=hashlib.sha256(scene).hexdigest()[:16]
        for suffix,tag in (("", "motion"),("-break","collapse"),("-course","course")):
            movie=DOC/"shots"/f"{name}-{digest}{suffix}.mp4"
            if movie.is_file():
                content=movie.read_bytes()
                sources[name+"-"+tag]="data:video/mp4;base64,"+enc(content)
                notes=movie.with_suffix(".json")
                if notes.is_file():
                    meta=json.loads(notes.read_text(encoding="utf-8"))
                    if hashlib.sha256(content).hexdigest()!=meta["sha256"]:
                        raise ValueError(f"{movie}: recheck the timing of the recording")
                    sources[name+"-"+tag+"-chapters"]=[
                        [(tick-meta["first_tick"])/meta["fps"],title]
                        for tick,_,title in meta["chapters"]
                    ]
        for suffix,tag in (("", "native"),("-break","break"),("-wreck","wreck")):
            image=DOC/"shots"/f"{name}-{digest}{suffix}.jpg"
            if image.is_file():
                sources[name+"-"+tag]="data:image/jpeg;base64,"+enc(image.read_bytes())
    payload=json.dumps([models,sources],separators=(',',':'))
    html=html.replace("__CODE__",code).replace("__BUNDLE__",payload)
    (DOC/"atlas.html").write_text(html,encoding="utf-8",newline="\n")

if __name__=="__main__":
    if "--page" not in sys.argv:
        stock()
        generated()
        fit()
        art()
        (CACHE/"contents.json").write_text(json.dumps([bundles,images],separators=(',',':')),encoding="utf-8")
        print("Exported",len(bundles),"variants")
    if "--data" not in sys.argv:
        page()
