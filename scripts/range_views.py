"""Capture the native range from fixed cameras and build an offline viewer.

Run from the repository with python -B scripts/range_views.py.
Optional --before accepts <view>.png from the baseline (75 degree FOV,
same eye and aim); --battle accepts the numbered --shots images.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

if __package__:
    from .world_capture import EXE, ROOT, capture_scene, png_size
    from .world_files import publish
else:
    from world_capture import EXE, ROOT, capture_scene, png_size
    from world_files import publish

SCENE = ROOT / "data/range-proving-ground-v2.ron"
OUT = ROOT / "out/proving-ground-v2/gallery"
LOOKS = {"golden": "День", "dusk": "Закат", "overcast": "Облачно"}
# Eye, aim, orthographic height (0 for perspective), vertical FOV in degrees.
# All positions and lengths are in decimetres in the actual game world.
VIEWS = {
    "steppe": ("Западный карьер", (4090,913,3440,3430,323,4135,0,38)),
    "glade": ("Лощина и заводи", (4110,639,3710,3490,317,4180,0,42)),
    "elm": ("Песчаная выработка", (3745,501,4100,3325,345,4347,0,41)),
    "amber": ("Кромка воды", (3205,493,4580,3520,324,4290,0,36)),
    "edge3": ("Северный уступ", (3430,328,4223,3415,335,4405,0,48)),
    "marsh": ("Мелководье", (3700,342,4170,3550,321,4260,0,50)),
    "bank": ("Низкий берег", (3595,362,4100,3420,324,4320,0,40)),
    "highpass": ("Через перевал", (4510,1210,2930,3340,361,4370,0,30)),
    "live": ("Перекрёсток", (4150,570,3350,3720,309,3800,0,41)),
    "dirt": ("Вдоль дороги", (3920,344,3515,3655,305,3820,0,42)),
    "pond": ("Восточный пруд", (4810,334,3695,4988,296,3810,0,54)),
    "wet": ("Отражения", (4884,308,3726,4970,275,3821,0,52)),
    "main": ("Огневые рубежи", (5670,495,3160,5590,292,3920,0,40)),
    "ridge": ("Хребет", (5370,342,3850,5540,387,4530,0,48)),
    "cliffs": ("Дальний массив", (5385,1160,3360,5080,437,6440,0,36)),
    "above": ("Площадка сверху", (5810,880,3460,5560,277,3850,670,40)),
    "basin": ("Карта выработки", (4462,865.6,2984,3310,367,4370,850,40)),
    "crown": ("Каменные зубцы", (5354,608,4062,5733,439,4540,0,49)),
    "front": ("Стенка уступа", (5920,427,3938,5804,439,4515,0,50)),
    "top": ("Профиль хребта", (6094,965,4124,5579,320,4607,0,39)),
    "north": ("Лес у ущелья", (4810,1016,6924,3630,564,9336,0,32)),
    "skyline": ("Дальние хребты", (5940,1032,5782,8080,671,7444,0,45)),
    "delta": ("Западная долина", (4700,872,5232,2380,446,2676,0,40)),
    "mesa": ("Восточные отроги", (5080,908,3640,7735,638,2960,0,36)),
    "line": ("Горизонт за базой", (7580,505,7780,9512,336,9535,0,30)),
    "rim": ("У края долины", (746,608,801,284,349,234,0,38)),
    "fork": ("Вид к перевалу", (7874,638,8174,5942,501,6501,0,41)),
}
# Extra diagnostic cameras belong to opt-in routes. Keep the archived
# gallery roster and every previously recorded camera unchanged.
STUDY_VIEWS = {
    **VIEWS,
    "toe": ("У подножия", (678,316,262,415,315,591,0,44)),
    "yard": ("Проезд по базе", (2740,918,3010,1510,275,1520,0,45)),
    "mirrorbase": ("Западная база", (8470,1190,7110,8470,273,8550,0,43)),
    "path": ("Откос у дороги", (1009,381,857,318,329,422,0,33)),
    "plateau": ("Плато", (1400,654,836,1573,302,246,0,45)),
    "southwide": ("Южный обрыв", (6605,2571,1233,6249,550,-323,0,49)),
    "eagle": ("Карта с высоты", (4813,5050,5231,4813,275,5001,12500,42)),
    # Low-angle views along the two road branches and a separate shore.
    "ford": ("Разъезд в низине", (4100,292,3388,4390,270,3270,0,45)),
    "rut": ("Колея к перевалу", (6545,289,5220,6819,261,5042,0,48)),
    "rutside": ("Мокрая обочина", (5526,290,6554,5230,266,6681,0,49)),
    "reedflat": ("Отмель у тростника", (3368,333,4385,3574,302,4238,0,49)),
    "gravel": ("Гравий крупно", (5451,322,6615,5393,266,6574,0,45)),
    "slip": ("Выезд из низины", (5734,325,6403,5668,219,6546,0,43)),
}
EVENTS = {
    "00-ready": "На позиции", "01-aim": "Наведение", "01-heavy": "Тяжёлые орудия",
    "02-flight": "Полёт", "03-contact": "Контакт", "04-exchange": "Обмен залпами",
    "05-dust": "Удар", "06-smoke": "Дым и воронки",
}
PAGE = "Proving-Ground-Gallery.html"


def baseline(camera):
    return (*camera[:7], 75)


def capture(exe, out, look, route, dimensions, hud=False):
    capture_scene(SCENE, exe, out, look, route, dimensions, hud=hud, zone=7)


def copy_images(src, dest, names):
    copied = []
    for name in names:
        path = src / (name + ".png")
        if path.is_file():
            dest.mkdir(parents=True, exist_ok=True)
            file = dest / path.name
            if file.resolve() != path.resolve():
                shutil.copyfile(path, file)
            copied.append(name)
    if not copied:
        raise ValueError(f"No matching captures in {src}")
    return copied


def build_viewer(out, looks, pairs, battle, previous="Исходник"):
    frames, pictures = [], []

    def photo(group, name):
        path = out / group / f"{name}.png"
        size = png_size(path)
        preview = path.with_suffix(".preview.jpg")
        if not preview.is_file() or preview.stat().st_mtime_ns < path.stat().st_mtime_ns:
            pictures.append(str(path))
        return {"image": path.relative_to(out).as_posix(), "size": size,
                "preview": preview.relative_to(out).as_posix()}

    for key, title in looks.items():
        images = [dict(id=name, title=label, camera=pose, **photo(key, name))
                  for name, (label, pose) in VIEWS.items()]
        frames.append(dict(id=key, title=title, images=images))
    if pairs:
        images = []
        for name in pairs:
            label, pose = VIEWS[name]
            before, after = photo("before", name), photo("after", name)
            if before["size"] != after["size"]:
                raise ValueError(f"Different sizes for {name}. Capture both at the same resolution.")
            images.append(dict(id=name, title=label, camera=baseline(pose), before=before, **after))
        frames.append(dict(id="compare", title="До и после", images=images, previous=previous))
    if battle:
        images = [dict(id=name, title=EVENTS[name], **photo("battle", name)) for name in battle]
        frames.append(dict(id="battle", title="Бой", images=images))
    if pictures:
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/image-preview.py"), *pictures,
                        "--max-dimension", "1440"], check=True, stdout=subprocess.DEVNULL)
    write_page(out / PAGE, frames)


def write_page(path, frames):
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    payload = json.dumps(frames, ensure_ascii=False, allow_nan=False).replace("<", "\\u003c")
    page = template.replace("/*GALLERY*/[]", payload)
    publish(path, page.encode())
    print(path)


def fingerprint(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def manifest(out, looks, pairs):
    # The historical reference is supplied by the user. Track it separately
    # from frames captured by the current executable. Battle stills are
    # checked against the actual movie timeline by range_review.
    def hashes(group, names):
        return {key: fingerprint(out/group/f"{key}.png") for key in names}

    return dict(cameras={k: list(v[1]) for k, v in VIEWS.items()},
                images={look: hashes(look, VIEWS) for look in looks},
                comparison={k: dict(before=fingerprint(out/"before"/f"{k}.png"),
                                    after=fingerprint(out/"after"/f"{k}.png"),
                                    camera=list(baseline(VIEWS[k][1]))) for k in pairs})


def record_reference(out, scene, exe, zone, names, title, *, resume=False):
    """Single camera per launch also works on the archived seven-coordinate renderer."""
    names = list(names)
    checkpoint = out / "baseline.partial.json"
    final = out / "baseline.json"
    if not title or not names or len(set(names)) != len(names):
        raise ValueError("Record a named reference with distinct cameras")
    if final.exists() or (not resume and any(out.iterdir())):
        raise ValueError("Use an empty directory or resume an interrupted reference")

    def inputs():
        return {"scene": fingerprint(scene), "exe": fingerprint(exe)}

    plan = dict(inputs=inputs(), title=title, look="golden", zone=zone,
                route={k: list(baseline(VIEWS[k][1])) for k in names})
    images = {}

    def save():
        publish(checkpoint, (json.dumps(dict(plan=plan, images=images),
                                       indent=2, ensure_ascii=False)+"\n").encode())

    if resume:
        data = json.loads(checkpoint.read_bytes())
        images = data["images"]
        # --exclude may drop a pending camera incompatible with the earlier
        # renderer. The camera, order and hash of every completed pair stay fixed.
        previous = data["plan"]
        previous["route"] = {k: v for k, v in previous["route"].items() if k in names}
        if (previous != plan or list(previous["route"]) != names
                or list(images) != names[:len(images)]
                or {p.stem for p in out.glob("*.png")} != set(images)):
            raise ValueError("Archive inputs, cameras or completed frames changed")
        check_reference(dict(plan, images=images), out, images)
        for key in images:
            if png_size(out/f"{key}.png") != (1920, 1080):
                raise ValueError(f"Bad size in saved reference: {key}")
        # Keep the error log even if the retry fails for a different reason.
        log = out / "capture.log"
        if log.exists():
            for n in range(1, 10000):
                saved = out / f"interrupted-{n}.log"
                if not saved.exists():
                    log.rename(saved)
                    break
            else:
                raise ValueError("Archive has too many interrupted logs")
    save()
    for name in names[len(images):]:
        pose = baseline(VIEWS[name][1])
        print(name, flush=True)
        capture_scene(scene, exe, out, "golden", {name: pose[:7]}, "1920,1080", hud=True, zone=zone)
        (out/"capture.log").replace(out/f"{name}.log")
        if plan["inputs"] != inputs():
            raise ValueError("Archive changed during capture")
        images[name] = dict(camera=list(pose), sha256=fingerprint(out/f"{name}.png"))
        save()
    if plan["inputs"] != inputs():
        raise ValueError("Archive changed during capture")
    report = dict(inputs=plan["inputs"], title=title, look="golden", zone=zone, images=images)
    check_reference(report, out, names)
    publish(final, (json.dumps(report, indent=2, ensure_ascii=False)+"\n").encode())
    checkpoint.unlink()


def check_reference(info, folder, keys):
    if (info["look"] != "golden" or not info["title"]
            or set(info["images"]) != set(keys) or set(info["inputs"]) != {"scene", "exe"}):
        raise ValueError("Baseline inputs are incomplete or different")
    for key in keys:
        expected = dict(camera=list(baseline(VIEWS[key][1])), sha256=fingerprint(folder/f"{key}.png"))
        if info["images"][key] != expected:
            raise ValueError(f"{key}: the reference image or the camera changed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--looks", nargs="+", choices=LOOKS, default=list(LOOKS))
    parser.add_argument("--dimensions", default="1920,1080")
    parser.add_argument("--before", type=Path, help="Original PNGs with the same eye/aim and 75° FOV")
    parser.add_argument("--record-reference", type=Path, help="Record a complete earlier .ron using --exe")
    parser.add_argument("--resume-reference", action="store_true", help="Validate and resume a partial --record-reference")
    parser.add_argument("--reference-title", default="Исходник")
    parser.add_argument("--reference-zone", type=int, default=1)
    parser.add_argument("--exclude", nargs="+", choices=VIEWS, default=[])
    parser.add_argument("--battle", type=Path, help="Folder of captures with numbered battle labels")
    parser.add_argument("--gallery-only", action="store_true", help="Rebuild the page from existing files")
    args = parser.parse_args()
    looks = {key: LOOKS[key] for key in args.looks}
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.record_reference:
        if args.before or args.battle or args.gallery_only or args.dimensions != "1920,1080":
            parser.error("Record the earlier version separately, at 1920,1080")
        record_reference(out, args.record_reference.resolve(strict=True), args.exe.resolve(strict=True),
                         args.reference_zone, [k for k in VIEWS if k not in args.exclude],
                         args.reference_title, resume=args.resume_reference)
        return
    if args.exclude or args.resume_reference:
        parser.error("--exclude and --resume-reference only apply to --record-reference")
    if args.before and (args.before/"baseline.partial.json").exists():
        parser.error("Incomplete baseline. Resume recording before using --before.")
    reference = None
    if args.before and (args.before/"baseline.json").is_file():
        reference = json.loads((args.before/"baseline.json").read_bytes())
        check_reference(reference, args.before, [k for k in VIEWS if (args.before/f"{k}.png").is_file()])
    pairs = copy_images(args.before, out / "before", VIEWS) if args.before else []
    battle = copy_images(args.battle, out / "battle", EVENTS) if args.battle else []
    if not args.gallery_only:
        exe = args.exe.resolve(strict=True)
        info = {p.name: fingerprint(p) for p in (exe, SCENE)}
        for key in looks:
            capture(exe, out/key, key, {n: v[1] for n, v in VIEWS.items()}, args.dimensions)
        if pairs:
            capture(exe, out/"after", "golden",
                    {n: baseline(VIEWS[n][1]) for n in pairs}, args.dimensions, hud=True)
        if info != {p.name: fingerprint(p) for p in (exe, SCENE)}:
            raise ValueError("Binary or scenario changed during capture")
        info.update(manifest(out, looks, pairs), reference=reference)
        publish(out / "build.json", (json.dumps(info, indent=2) + "\n").encode())
    build_viewer(out, looks, pairs, battle, reference["title"] if reference else "Исходник")


if __name__ == "__main__":
    main()
