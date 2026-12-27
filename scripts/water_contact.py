"""Reproduce the two native water contact tests on the Proving Ground.

Use --out with a new folder for an offline comparison. Only the optical
response advances, 20 samples/s. The simulation and all camera poses stay
fixed, with five pre-contact frames and three samples after the 3.2 s tail.
"""
from argparse import ArgumentParser
import json
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from . import range_views as views, range_film as film, world_capture as capture
    from .world_files import finish
else:
    import range_views as views
    import range_film as film
    import world_capture as capture
    from world_files import finish

N = capture.CONTACT_SAMPLES
RATE = 20
FIRST = 5
END = 69
SIZE = (1280,720)
MARKS = (4,5,7,10,15,20,25,30,39,45,46,62,70)
METHODS = ("ring","flux")
TESTS = {
    # X, surface Y, Z in dm, then a static eye/target/ortho-height/FOV.
    "pond": ("Пруд", (4968,267,3798), (4884,308,3726,4970,267,3821,0,42)),
    # Projected water cells end at Z 4128 and resume at 4145. At 720p,
    # row 336 crosses the dry strip, including the slight camera tilt.
    "split": ("Две лужи", (3716,312,4151), (3704,510,4139.05,3704,312,4139,95,34)),
}

def frame(root, mode, i):
    return root/mode/f"{i:04}.png"


def pixels(path):
    if views.png_size(path) != SIZE:
        raise ValueError(f"Unexpected size in {path}")
    with Image.open(path) as im:
        return np.asarray(im.convert("RGB"), "i2")


def metrics(ref, image, split):
    delta = np.max(np.abs(image-ref),axis=2)
    result = dict(max_delta=int(delta.max()), changed=int(np.sum(delta>12)))
    if split:
        result.update(upper_max=int(delta[:336].max()), upper_changed=int(np.sum(delta[:336]>12)),
                      lower_changed=int(np.sum(delta[336:]>12)))
    return result


def verify(rows, split):
    for method in METHODS:
        series = rows[method]
        if len(series) != N:
            raise ValueError("Incomplete contact playback")
        if any(s["max_delta"] for s in series[:FIRST]+series[END:]):
            raise ValueError("Water changed before contact or did not return to rest")
        key = "lower_changed" if split else "changed"
        if not any(s[key] for s in series[FIRST:END]):
            raise ValueError("The impact is missing")
    if split:
        if not any(s["upper_changed"] for s in rows["ring"]):
            raise ValueError("Analytic control did not reach the upper pool")
        if any(s["upper_max"] for s in rows["flux"]):
            raise ValueError("The upper pool changed in response to a disconnected contact")


def analyze(root, name):
    split = name=="split"
    ref = pixels(frame(root,"ring",0))
    rows = {}
    for method in METHODS:
        series = []
        for i in range(N):
            path = frame(root, method, i)
            series.append(dict(index=i, sha256=views.fingerprint(path),
                               **metrics(ref, pixels(path), split)))
        rows[method] = series
    verify(rows, split)
    return rows

def capture_pair(scene, exe, root, contact, pose):
    """Use one frozen background for the full control and depth sequences."""
    if root.exists() and any(root.iterdir()):
        raise ValueError(f"Choose an empty water pair folder, found {root}")
    capture.capture_scene(scene, exe, root, "golden",
                          {f"{i:04}":pose for i in range(2*N)}, "1280,720",
                          zone=7, water_contact=(*contact, "pair"), interval=2)
    for offset, mode in enumerate(METHODS):
        (root/mode).mkdir()
        for i in range(N):
            (root/f"{offset*N+i:04}.png").rename(frame(root,mode,i))
    return views.fingerprint(root/"capture.log")


def render(scene, exe, out, encoder, names):
    if out.exists() and any(out.iterdir()):
        raise ValueError(f"Choose an empty water test folder, found {out}")
    if not names or len(set(names)) != len(names):
        raise ValueError("Choose distinct water tests")
    out.mkdir(parents=True, exist_ok=True)
    inputs = {path.name: views.fingerprint(path) for path in (scene,exe)}
    output = dict(inputs=inputs, size=list(SIZE), fps=RATE, first=FIRST, end=END,
                  threshold=12, row_split=336, samples=N, trials={})
    pages = []
    for name in names:
        title, contact, pose = TESTS[name]
        root = out/name
        movies = {}
        paired_log = capture_pair(scene, exe, root, contact, pose)
        rows = analyze(root,name)
        for mode in METHODS:
            files = [frame(root,mode,i) for i in range(N)]
            movie = root/f"{mode}.mp4"
            film.encode(encoder,movie,files,RATE,SIZE)
            movies[mode] = views.fingerprint(movie)
            subprocess.run([sys.executable,"-B",views.ROOT/"scripts/image-preview.py",
                            *(files[i] for i in MARKS),"--max-dimension","1088"],
                           stdout=subprocess.DEVNULL,check=True)
        output["trials"][name] = dict(pose=pose,cell=contact,rows=rows,movies=movies,
                                     paired_log=paired_log)

        def photo(mode, i):
            path = frame(root, mode, i)
            return dict(image=path.relative_to(out).as_posix(),size=SIZE,
                        preview=path.with_suffix(".preview.jpg").relative_to(out).as_posix())

        images = []
        for i in MARKS:
            label = "До касания" if i<FIRST else f"{(i-FIRST)/RATE:.2f} с".replace(".",",")
            msg = "Контрольный удар по поверхности. Камера, ветер и объём воды зафиксированы."
            if name=="split":
                old,new = [rows[m][i]["upper_changed"] for m in METHODS]
                msg = (f"Удар пришёлся по нижней луже. В верхней части кадра разница с покоем "
                       f"больше 12 из 255 слева у {old} пикселей, справа у {new}.")
            images.append(dict(id=f"{i:04}",title=label,camera=pose,description=msg,
                               before=photo("ring",i),**photo("flux",i)))
        clips = [dict(title=caption, path=(root/f"{m}.mp4").relative_to(out).as_posix())
                 for m,caption in zip(METHODS, ("Кольца", "Волна по глубине"), strict=True)]
        pages.append(dict(id=name,title=title,images=images,contactVideos=clips,previous="Кольца",
                          current="Волна по глубине",brand="Реакция воды",
                          note="Мир на паузе · 72 отсчёта по 50 мс · В режиме сравнения слева показаны кольца."))
    if inputs != {path.name: views.fingerprint(path) for path in (scene,exe)}:
        raise ValueError("Inputs changed during the paired native test")
    views.write_page(out/"index.html", pages)
    output["page"] = views.fingerprint(out/"index.html")
    finish([(out/"results.json",(json.dumps(output,indent=2,allow_nan=False)+"\n").encode())])


if __name__=="__main__":
    cli = ArgumentParser(description=__doc__)
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--ffmpeg",type=Path)
    cli.add_argument("--exe",type=Path,default=views.EXE)
    cli.add_argument("--tests",nargs="+",choices=TESTS,default=list(TESTS))
    opt = cli.parse_args()
    render(views.SCENE,opt.exe.resolve(strict=True),opt.out.resolve(),
           film.ffmpeg_binary(opt.ffmpeg),opt.tests)
