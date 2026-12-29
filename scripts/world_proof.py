"""Show what a ground pack changes in the game with two matching native captures.

Supply --base to frame the edited region automatically. Without it, compare a
zone with the game's default ground to the same zone with the requested pack.
Use --route to survey the map, --views for gallery poses or repeat --camera on any map.
"""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from . import world_survey as ws
    from .range_views import LOOKS, ROUTES, STUDY_VIEWS as VIEWS, fingerprint, write_page
    from .world_capture import EXE, ROOT, capture_scene, png_size
    from .world_files import publish
else:
    import world_survey as ws
    from range_views import LOOKS, ROUTES, STUDY_VIEWS as VIEWS, fingerprint, write_page
    from world_capture import EXE, ROOT, capture_scene, png_size
    from world_files import publish

TITLES = {"zone": "Игровая камера", "top": "Вид сверху", "slope": "Со склона", "reverse": "Обратная сторона"}


def route_for(views=None, cameras=None, *, route=None):
    """Use a stable prescribed route when comparing changes across an entire map."""
    if sum(bool(option) for option in (views,cameras,route))>1:
        raise ValueError("Choose a route, named views or manual cameras")
    if route is not None:
        if route not in ROUTES:
            raise ValueError(f"Unknown camera route {route}")
        views = ROUTES[route]
    if views:
        if len(set(views)) != len(views) or not all(v in VIEWS for v in views):
            raise ValueError("Expected distinct named views")
        return {key: VIEWS[key][1] for key in views}
    if not cameras:
        return None
    route = {}
    for i, text in enumerate(cameras):
        pose = tuple(float(n) for n in text.split(","))
        if (len(pose) != 8 or not all(math.isfinite(v) for v in pose)
                or math.hypot(pose[0]-pose[3], pose[2]-pose[5]) <= .01
                or pose[6] < 0 or not 20 <= pose[7] <= 90):
            raise ValueError("Expected eye xyz, aim xyz, ortho span >= 0 and FOV 20..90, looking off vertical")
        route[f"view-{i+1:02d}"] = pose
    return route


def exterior_deltas(left, right):
    """Lighting and height share a projection. Count each changed site once."""
    for height, sunlight, bounce in ((11,14,16), (13,15,17)):
        if height >= len(left):
            continue
        moved = (left[height] != right[height]).any(axis=-1)
        for channel in (sunlight, bounce):
            if channel < len(left):
                moved |= (left[channel] != right[channel]).any(axis=-1)
        if height == 11 and len(left) >= 22:
            # Even ridge samples coincide with the distant light receivers.
            # Count a shared edge once. A change to a fine-only sample must
            # still take the camera to the new rock face.
            nz,nx = moved.shape
            for q in range(4):
                layer = 18+q
                fine = (left[layer] != right[layer]).any(axis=-1)
                if q & 1:
                    fine[:,0] = False
                if q & 2:
                    fine[0,:] = False
                z,x = np.nonzero(fine)
                ax = x + (q & 1)*(nx-1)
                az = z + (q >> 1)*(nz-1)
                dup = (ax%2==0)&(az%2==0)&moved[az//2,ax//2]
                fine[z[dup],x[dup]] = False
                yield layer, fine
        yield height, moved


def changes(before, after, terrain):
    """Only compare packs for the same physical surface, projections and suns."""
    if min(len(before),len(after)) < ws.HEADER.size:
        raise ValueError("Truncated ground survey header")
    first = ws.HEADER.unpack_from(before)
    nz, nx = terrain.height.shape
    counts = {b"RTSVGS01":6,b"RTSVGS02":7,b"RTSVGS03":8,b"RTSVGS04":12}
    counts.update((tag, size) for size, tag in ws.VERSIONS.items())
    count = counts.get(first[0])
    if (not count or first[1:7] != (nx*ws.PITCH, nz*ws.PITCH, ws.PITCH, count, 0, 0)
            or first[7] != terrain.key or before[:40] != after[:40]
            or before[48:ws.HEADER.size] != after[48:ws.HEADER.size]):
        raise ValueError("The two surveys must use the same map, format, lights and apron")

    def layers(raw):
        if len(raw) != ws.HEADER.size+count*nz*nx*4:
            raise ValueError("Invalid byte counts for a ground survey")
        return np.frombuffer(raw, "u1", offset=ws.HEADER.size).reshape(count, nz, nx, 4)

    a, b = layers(before), layers(after)
    delta = a != b
    counts = delta.sum(axis=(1, 2))
    fields = {key: int(counts[i,j]) for i, names in enumerate(ws.ALL_LAYERS[:count])
              for j, key in enumerate(names) if counts[i,j]}
    if not fields:
        raise ValueError("The ground packs are identical")
    # Planes 11 and 13..21 are outside the map. Never aim at an unrelated patch
    # of playable soil because a distant ridge shares its texel index.
    changed = delta[:11].any(axis=(0,3))
    if count > 12:
        changed |= delta[12].any(axis=2)
    if count > 22:
        changed |= delta[22:].any(axis=(0,3))
    exterior = sum(int(changed.sum()) for _,changed in exterior_deltas(a,b))
    # Material properties also live in dry cells for future flooding. Prefer
    # the current free surface when the artist has changed only the medium.
    wet = changed & (terrain.water > 0)
    focus = wet if set(fields).issubset(ws.LAYERS[6]) and wet.any() else changed
    return dict(cells=int(changed.sum())+exterior, exterior_cells=exterior,
                focus=int(focus.sum()), fields=fields), focus


def exterior_cameras(terrain, before, after):
    """Look outward from inside play on the affected sides of the map."""
    nz,nx = terrain.height.shape
    def survey(raw):
        return np.frombuffer(raw,"u1",offset=ws.HEADER.size).reshape(-1,nz,nx,4)

    a,b = survey(before),survey(after)
    origins = []
    for plane, mask in exterior_deltas(a,b):
        z,x = np.where(mask)
        if not z.size:
            continue
        if plane >= 18:
            q = plane-18
            u = ((x+(q & 1)*(nx-1))*.5+.5)*5/nx-2.
            v = ((z+(q >> 1)*(nz-1))*.5+.5)*5/nz-2.
        elif plane == 11:
            u,v = (x+.5)*5/nx-2.,(z+.5)*5/nz-2.
        else:
            u,v = ws.terrain_belt.coordinates(z,x,nz,nx)
        y = np.maximum(*(c[plane,z,x,0].astype("f")+256.*c[plane,z,x,1] for c in (a,b)))
        origins.append((u,v,y))
    if not origins:
        return {}
    u,v,heights = (np.concatenate(fields) for fields in zip(*origins))
    side = np.argmax(np.stack([-u,u-1.,-v,v-1.]),axis=0)
    size = np.array([nx,nz])*ws.PITCH
    top = float(np.maximum(terrain.height,terrain.water).max())
    routes = {}
    for k,name in enumerate(("west","east","north","south")):
        select = np.where(side==k)[0]
        if not len(select):
            continue
        samples = np.stack([u[select],v[select]],axis=1)
        at = np.argmin(np.sum((samples-np.median(samples,axis=0))**2,axis=1))
        idx = select[at]
        goal = samples[at]*size
        eye = samples[at].clip(.14,.86)*size
        if np.linalg.norm(goal-eye)<ws.PITCH:
            eye[k//2] = size[k//2]*(.7 if k%2==0 else .3)
        y = float(heights[idx])
        routes["rim-"+name] = (round(eye[0],2),round(top+120.,2),round(eye[1],2),
                               round(goal[0],2),y,round(goal[1],2),0,49)
    return routes


def cameras(terrain, focus):
    """Fit the edited rectangle, then find two clear sightlines over the actual terrain."""
    z, x = np.where(focus)
    pitch = ws.PITCH
    nx, nz = terrain.height.shape[::-1]
    cx = float(x.min()+x.max()+1)*pitch/2
    cz = float(z.min()+z.max()+1)*pitch/2
    surface = np.maximum(terrain.height, terrain.water)
    cy = float(np.median(surface[focus]))
    # Include the bank or shoulder beyond the paint, even for one-cell edits.
    radius = max(60., .5*pitch*math.hypot(int(np.ptp(x))+1, int(np.ptp(z))+1))
    top = max(cy+2*radius+120, float(surface.max())+100)
    views = {"top": (cx, top, cz+1, cx, cy, cz, round(radius*2.35, 2), 42)}
    for name, angle in [("slope", -.78), ("reverse", 2.36)]:
        options = []
        for offset in (0., -.32, .32, -.64, .64, -1., 1., -1.32, 1.32):
            a = angle + offset
            dx, dz = 2.45*radius*math.cos(a), 2.45*radius*math.sin(a)
            if not (0 <= cx+dx < nx*pitch and 0 <= cz+dz < nz*pitch):
                continue
            t = np.linspace(.10, 1., 64)
            ix = ((cx+t*dx)/pitch).astype(int)
            iz = ((cz+t*dz)/pitch).astype(int)
            lift = max(1.48*radius, float(np.max((surface[iz,ix]+5-cy)/t)))
            options.append((lift+abs(offset)*radius*.32, (cx+dx, cy+lift, cz+dz)))
        if options:
            eye = min(options)[1]
            views[name] = (*[round(v, 2) for v in eye], cx, cy, cz, 0, 48)
    return views


def difference(a, b):
    with Image.open(a) as old, Image.open(b) as new:
        if old.size != new.size:
            raise ValueError("Capture dimensions changed")
        delta = np.abs(np.asarray(new.convert("RGB"), "i2") - np.asarray(old.convert("RGB"), "i2"))
    return {"pixels": int(delta.shape[0]*delta.shape[1]),
            "changed": int(np.count_nonzero(delta.max(axis=2) > 12)),
            "mean_rgb_delta": round(float(delta.mean()), 5)}


def return_deltas(route, folder):
    """Compare successive visits to identical poses within one paused flight."""
    last, results = {}, {}
    for key, pose in route.items():
        if pose is None:
            continue
        camera = tuple(pose)
        prev = last.get(camera)
        last[camera] = key
        if prev is None:
            continue
        with Image.open(folder/f"{prev}.png") as first, Image.open(folder/f"{key}.png") as second:
            if first.size != second.size:
                raise ValueError("Return capture dimensions changed")
            a, b = [np.asarray(image.convert("RGB"), "i2") for image in (first, second)]
        diff = np.abs(a-b).max(axis=2)
        h, w = diff.shape
        centre = diff[h//4:h-h//4, w//4:w-w//4]
        results[key] = dict(previous=prev, pixels=diff.size, above_9=int((diff > 9).sum()),
                            centre_pixels=centre.size, centre_above_9=int((centre > 9).sum()),
                            mean_peak=round(float(diff.mean()), 5))
    return results


def build(scene, exe, out, survey, base, look, zone, sampler=None, *, route=None, labels=None,
          materials=None):
    prescribed = bool(route)
    if materials is not None and base:
        raise ValueError("Compare either two surveys or one material candidate with a fixed survey")
    if base:
        terrain = ws.sample(scene, sampler)
        for pack in (base, survey):
            subprocess.run([ws.sampler(sampler), scene, "--check", pack], check=True)
        before, after = base.read_bytes(), survey.read_bytes()
        edit, focus = changes(before, after, terrain)
        if not route:
            route = cameras(terrain, focus) if focus.any() else {}
            if edit["exterior_cells"]:
                route.update(exterior_cameras(terrain, before, after))
        del before, after
    else:
        edit, route = None, route or {"zone": None}
    sources = {"scene": scene, "exe": exe, "survey": survey}
    if base:
        sources["base"] = base
    if materials is not None:
        sources["candidate"] = materials / "candidate.json"
        subprocess.run([ws.sampler(sampler), scene, "--check", survey], check=True)
    hashes = {key: fingerprint(p) for key,p in sources.items()}
    reference = survey if materials is not None else base
    for side, pack in (("before", reference), ("after", survey)):
        folder = out/side
        capture_scene(scene, exe, folder, look, route, "1920,1080", zone=zone, survey=pack,
                      materials=materials if side == "after" else None)
        subprocess.run([sys.executable, "-B", str(ROOT/"scripts/image-preview.py"),
                        *(str(folder/f"{key}.png") for key in route), "--max-dimension", "1440"],
                       check=True, stdout=subprocess.DEVNULL)
    if any(fingerprint(p) != hashes[key] for key,p in sources.items()):
        raise ValueError("Surface inputs changed during comparison")
    shots, images = {}, []
    for key, pose in route.items():
        first, second = (out/side/f"{key}.png" for side in ("before", "after"))
        stats = difference(first, second)
        shots[key] = dict(before=fingerprint(first), after=fingerprint(second), pose=pose, **stats)
        percent = f"{100*stats['changed']/stats['pixels']:.2f}".replace(".", ",")
        message = f"Изменение больше 12 из 255 хотя бы в одном канале у {percent}% пикселей."
        def photo(path):
            return dict(image=path.relative_to(out).as_posix(), size=png_size(path),
                        preview=path.with_suffix(".preview.jpg").relative_to(out).as_posix())
        title = VIEWS[key][0] if prescribed and key in VIEWS else TITLES.get(key, f"Камера {len(images)+1}")
        images.append(dict(id=key, title=title, description=message,
                           camera=pose, before=photo(first), **photo(second)))
    report = dict(scene=scene.name, inputs=hashes, zone=zone, look=look, edit=edit, shots=shots)
    visits = {side: return_deltas(route, out/side) for side in ("before", "after")}
    if visits["after"]:
        report["returns"] = visits
    publish(out/"proof.json", (json.dumps(report, indent=2, ensure_ascii=False)+"\n").encode())
    note = scene.name + (" · Ячеек с правкой " + str(edit["cells"]) + " · " +
                         ", ".join(edit["fields"]) if edit else " · Штатная поверхность и подключённые поля")
    previous, current = labels or (("До правки", "После") if base else ("Игра", "С полями"))
    if materials is not None:
        note = scene.name + " · Подмена материала · " + hashes["candidate"][:12]
        previous, current = labels or ("Штатный", "Вариант")
    write_page(out/"index.html", [dict(id="compare", title=LOOKS[look], images=images,
                                       previous=previous, current=current,
                                       brand="Проверка рельефа", note=note)])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--survey", required=True, type=Path)
    comparison = parser.add_mutually_exclusive_group()
    comparison.add_argument("--base", type=Path)
    comparison.add_argument("--materials", type=Path, help="Compare candidate KTX2 arrays on a fixed survey")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--zone", type=int, default=1)
    parser.add_argument("--look", choices=LOOKS, default="golden")
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--labels", nargs=2, metavar=("BEFORE", "AFTER"))
    route = parser.add_mutually_exclusive_group()
    route.add_argument("--route", choices=ROUTES, help="Reuse a complete map inspection route")
    route.add_argument("--views", nargs="+", choices=VIEWS, help="Reuse named Proving Ground cameras")
    route.add_argument("--camera", action="append", help="Eye x,y,z and aim x,y,z in dm, ortho span, FOV")
    args = parser.parse_args()
    try:
        shots = route_for(args.views, args.camera, route=args.route)
    except ValueError as exc:
        parser.error(str(exc))
    build(args.scene.resolve(strict=True), args.exe.resolve(strict=True), args.out.resolve(),
          args.survey.resolve(strict=True), args.base.resolve(strict=True) if args.base else None,
          args.look, args.zone, args.sampler, route=shots, labels=args.labels,
          materials=args.materials.resolve(strict=True) if args.materials else None)
