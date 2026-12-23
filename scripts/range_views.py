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


def record_reference(out, scene, exe, zone, names, title):
    """Single camera per launch also works on the archived seven-coordinate renderer."""
    if not names or not title or any(out.iterdir()):
        raise ValueError("Record a named reference in an empty directory")
    sources = {"scene": fingerprint(scene), "exe": fingerprint(exe)}
    images = {}
    for name in names:
        pose = baseline(VIEWS[name][1])
        print(name, flush=True)
        capture_scene(scene, exe, out, "golden", {name: pose[:7]}, "1920,1080", hud=True, zone=zone)
        (out/"capture.log").replace(out/f"{name}.log")
        images[name] = dict(camera=list(pose), sha256=fingerprint(out/f"{name}.png"))
    if sources != {"scene": fingerprint(scene), "exe": fingerprint(exe)}:
        raise ValueError("Archive changed during capture")
    report = dict(inputs=sources, title=title, look="golden", zone=zone, images=images)
    publish(out/"baseline.json", (json.dumps(report, indent=2, ensure_ascii=False)+"\n").encode())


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
                         args.reference_title)
        return
    if args.exclude:
        parser.error("--exclude only applies to --record-reference")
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
