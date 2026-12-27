"""Publish one local review of a complete Proving Ground build and its evidence.

This never launches the game. It refuses to attach old footage or timings
from a different executable, scenario or camera to the candidate.
"""
import argparse
import csv
from hashlib import sha256
import json
import math
from pathlib import Path
import re

if __package__:
    from . import range_scale as scale
    from .proving_ground import frontline_scene, solo_scene
    from .range_views import EVENTS, EXE, LOOKS, PAGE, ROOT, SCENE, VIEWS, check_reference, fingerprint, manifest, png_size
    from .range_film import RAILS, events
    from .world_files import finish
else:
    import range_scale as scale
    from proving_ground import frontline_scene, solo_scene
    from range_views import EVENTS, EXE, LOOKS, PAGE, ROOT, SCENE, VIEWS, check_reference, fingerprint, manifest, png_size
    from range_film import RAILS, events
    from world_files import finish

OUT = ROOT / "out/proving-ground-v2"
SEASON_VIEWS = ("glade", "elm", "steppe", "dirt", "wet", "pond", "live", "marsh")
SIZES = {"gallery": (1920, 1080), "4K": (3840, 2160)}
SCENES = {"zone7": "Западный карьер", "front": "Ближний бой"}


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def require(condition, where):
    if not condition:
        raise ValueError(f"Missing, mismatched or stale review input: {where}")


def check_inputs(found, expected, label):
    for name, value in expected.items():
        require(found.get(name, "").lower() == value.lower(), f"{label} / {name}")


def comparison_set(available):
    """Require a quarry, a shore and a readable mountain view in the old renderer."""
    return ("steppe", "pond", "highpass" if "ridge" not in available and "highpass" in available else "ridge")


def check_gallery(folder, inputs, size, looks, events_dir=None):
    info = read(folder / "build.json")
    check_inputs(info, inputs, folder)
    pairs = list(info["comparison"])
    require(set(comparison_set(pairs)) <= set(pairs) if events_dir else not pairs,
            folder / "comparison")
    if events_dir:
        require(info.get("reference"), folder/"before")
        check_reference(info["reference"], folder/"before", pairs)
    actual = manifest(folder, looks, pairs)
    require(all(info[k] == v for k, v in actual.items()), folder / "build.json")
    page = (folder / PAGE).read_text(encoding="utf-8")
    groups = {look: VIEWS for look in looks}
    if events_dir:
        groups.update(before=pairs, after=pairs, battle=EVENTS)
    for group, names in groups.items():
        for name in names:
            image = folder / group / f"{name}.png"
            require(png_size(image) == size and f'"{group}/{name}.png"' in page, image)
            preview = image.with_suffix(".preview.jpg")
            require(preview.stat().st_size and preview.stat().st_mtime_ns >= image.stat().st_mtime_ns, preview)
            if group == "battle":
                require(fingerprint(image) == fingerprint(events_dir / image.name), image)
    return dict(cameras=len(VIEWS), lighting=list(looks), comparisons=pairs, size=size,
                reference=info.get("reference"))


def check_scale(folder, exe):
    require((folder/"column.ron").read_bytes() == scale.column_scene(SCENE.read_bytes()), folder)
    info = read(folder/"build.json")
    require(info == scale.manifest(folder, exe), folder/"build.json")
    for name in scale.VIEWS:
        image = folder/f"{name}.png"
        require(png_size(image) == SIZES["4K"], image)
        preview = image.with_suffix(".preview.jpg")
        require(preview.stat().st_size and preview.stat().st_mtime_ns >= image.stat().st_mtime_ns, preview)
    return info


def check_movie(folder, key, inputs, *, size=SIZES["gallery"]):
    film = folder / f"{key}.mp4"
    report = read(film.with_suffix(".json"))
    check_inputs(report["sha256"], {**inputs, film.name: fingerprint(film)}, film)
    frames, count, rate = report["frames"], report["count"], report["rate"]
    require(report["dimensions"] == list(size), film)
    if key == "battle":
        require(count >= 150 and rate == 20 and report["simulation"] == "ai-vs-ai", film)
        require(len(frames) == 1 and frames[0]["camera"] == list(VIEWS["live"][1]), film)
        shots = frames[0]["event_ticks"]
        live = folder / key
        require(shots == events((live/"capture.log").read_text(encoding="utf-8", errors="replace")), film)
        require(set(shots) == set(EVENTS), film)
        for name, tick in shots.items():
            require(1 <= tick <= count and fingerprint(live/f"{name}.png") ==
                    fingerprint(live/f"{tick:04}.png"), f"{film} / {name}")
    else:
        require(rate == 30 and report["simulation"] == "paused", film)
        require([item["name"] for item in frames] == list(RAILS), film)
        start = 0
        for rail in frames:
            require(rail["first"] == start and rail["look"] == RAILS[rail["name"]][0], film)
            start += len(rail["cameras"])
        require(start == count and count > 0, film)
    return dict(frames=count, seconds=count/rate, rate=rate, aa=report["aa"])


def validate_clip(folder, inputs, mode, size):
    info = check_movie(folder, "battle", inputs, size=size)
    record = read(folder/"battle.json")
    log = (folder/"battle"/"capture.log").read_text(encoding="utf-8", errors="replace")
    matches = re.findall(r"^CAPTURE complete: (\d+) images, (\d+) removed voxels", log, re.M)
    require(len(matches) == 1 and int(matches[0][0]) == info["frames"]
            and info["aa"] == mode and record["frames"][0]["look"] == "golden", folder)
    stats = re.findall(r"^frame=(\d+) .*? removed=(\d+) pending_edits=(\d+)", log, re.M)
    require(stats and int(matches[0][1]) > 0, folder)
    return dict(count=info["frames"], timeline=record["frames"], removed=int(matches[0][1]),
                samples=[list(row) for row in stats])


def check_materials(folder):
    record = read(folder/"index.json")
    require(record["page"] == fingerprint(folder/"index.html"), folder)
    maps = ROOT/"data/asset-studio/world"
    hashes = {f.name: fingerprint(f) for f in
              [maps/f"range-earth-{channel}.ktx2" for channel in ("color", "normal", "surface")]}
    require(record["original"] == hashes and not record["candidates"]
            and record["layers"] == ["sandstone-beds", "ochre-soil"], folder)
    return record["page"]


def check_water(folder, scene_hash, ground_key):
    record = read(folder/"water.json")
    require(record["page"] == fingerprint(folder/"index.html"), folder)
    maps = ROOT/"data/asset-studio/world"
    files = [maps/name for name in ("range-earth-color.ktx2", "range-earth-normal.ktx2", "range-sky.bin")]
    files += [ROOT/"scripts"/name for name in ("water_lab.html", "water_lab.frag", "water_waves.js")]
    require(record["inputs"] == {p.name: fingerprint(p) for p in files}, folder)
    require(record["scene"] == scene_hash and record["key"] == ground_key, folder)
    basins = record["basins"]
    require(len(basins) == 5 and all(b["litres"] >= b["wet"] > 0 for b in basins)
            and sum(b["litres"] for b in basins) == record["cells"], folder)
    return dict(page=record["page"], cells=record["cells"], basins=len(basins))

def check_contact(folder, inputs):
    """Match both probe positions and re-measure all four native sequences."""
    if __package__:
        from . import water_contact as contact
    else:
        import water_contact as contact
    packet = read(folder/"results.json")
    check_inputs(packet["inputs"], inputs, folder)
    require(packet["page"] == fingerprint(folder/"index.html"), folder)
    require(packet["size"] == list(contact.SIZE) and packet["fps"] == contact.RATE
            and packet["first"] == contact.FIRST and packet["end"] == contact.END
            and packet["samples"] == contact.N and packet["threshold"] == 12
            and packet["row_split"] == 336, folder)
    require(set(packet["trials"]) == set(contact.TESTS), "both water probes")
    for name, trial in packet["trials"].items():
        root = folder/name
        _, cell, pose = contact.TESTS[name]
        require(trial["cell"] == list(cell) and trial["pose"] == list(pose), root)
        if "paired_log" in trial:
            capture_log = root/"capture.log"
            require(fingerprint(capture_log) == trial["paired_log"], root)
            log = capture_log.read_text(encoding="utf-8", errors="replace")
            require(contact.capture.contact_logged(log, (*cell,"pair"))
                    and f"CAPTURE complete: {2*contact.N} images" in log, root)
        for mode in contact.METHODS:
            if "paired_log" not in trial:  # Archived runs used two processes.
                log = (root/mode/"capture.log").read_text(encoding="utf-8", errors="replace")
                require(contact.capture.contact_logged(log, (*cell,mode)) and "CAPTURE complete" in log, root)
            require(fingerprint(root/f"{mode}.mp4") == trial["movies"][mode], root)
            for i in contact.MARKS:
                path = contact.frame(root,mode,i).with_suffix(".preview.jpg")
                require(path.is_file() and path.stat().st_size>0, path)
        require(contact.analyze(root,name) == trial["rows"], root)
    split = packet["trials"]["split"]["rows"]
    return dict(frames=contact.N, ring=split["ring"][46]["upper_changed"],
                flux=split["flux"][46]["upper_changed"], page=packet["page"])


def check_action(folder, inputs):
    home = folder/"action"
    packet = read(home/"motion.json")
    check_inputs(packet["inputs"], inputs, home)
    require(packet["page"] == fingerprint(home/"index.html"), home)
    combat = packet["combat"]
    for key, path in [("spatial", folder/"film"), ("temporal", home/"history"), ("high", home/"high")]:
        size = SIZES["4K" if key == "high" else "gallery"]
        source = validate_clip(path, inputs, "temporal" if key == "temporal" else "spatial", size)
        require(source == combat, f"{key} timeline")
        sequence = sha256()
        for tick in range(1, source["count"]+1):
            sequence.update(bytes.fromhex(fingerprint(path/"battle"/f"{tick:04}.png")))
        require(sequence.hexdigest() == packet["sequence_sha256"][key], f"{key} sequence")
    require(packet["settings"] == dict(block_size=4, reference_scale=2, change_above=24,
                                       stable_at_most=1, preference_margin=3, skip_first_tick=True), home)
    results = packet["results"]
    for mode in ("spatial", "temporal"):
        rows = packet["rows"][mode]
        require([r["tick"] for r in rows] == list(range(2, combat["count"]+1)), f"{mode} ticks")
        total = sum(r["changing"] for r in rows)
        require(total > 0 and results[mode]["changing"] == total
                and results[mode]["changing_mae"] == round(sum(r["changing_error"] for r in rows)/total, 5)
                and results[mode]["earlier_share"] == round(sum(r["previous_preferred"] for r in rows)/total, 5),
                f"{mode} results")
    require([r["changing"] for r in packet["rows"]["spatial"]] ==
            [r["changing"] for r in packet["rows"]["temporal"]], "Common 4K reference")
    return results


def check_profile(data, info, scene, size, binary_hash, map_hash):
    key = f"{scene}-{size[1]}"
    view = info["WorldView"]
    require(info["Scenario"] == "world-battle" and data["valid_for_comparison"], key)
    require(info["BinarySha256"].lower() == binary_hash and info["RequestedWindow"] == list(size), key)
    require([i["Sha256"].lower() for i in info["InputHashes"] if i["Path"] == "profile-scene"]
            == [map_hash], key)
    require(view["Look"] == "golden" and view["AA"] == "spatial" and view["Model"] == "mesh", key)
    args = info["Arguments"]
    require({"--ai-vs-ai", "--start-battle", "--profile-background"} <= set(args)
            and not {"--paused", "--capture", "--camera-tour"}.intersection(args), key)
    if scene == "front":
        pose = VIEWS["live"][1]
        require(view["Camera"] == ",".join(map(str, pose[:7])) and int(view["Fov"]) == pose[7], key)
    else:
        require(view["Zone"] == 7 and view["Camera"] is None, key)
    context = data["actual_render_context"]["initial"]
    require(f"physical_size: {list(size)}" in context and "camera_sweep: false" in context, key)
    timing = data["frame_ms"]
    require(timing["samples"] > 0 and all(0 < timing[m] < math.inf for m in ("mean", "p99", "max")), key)
    require(data["measured_steps"] > 0 and data["state_hash"], key)
    gpu = re.search(r'adapter_name="([^"]+)" adapter_backend=(\w+)', data["actual_adapter"])
    require(gpu is not None, key)
    return dict(id=key, scene=scene, title=SCENES[scene], size=size, ticks=data["measured_steps"],
                state=data["state_hash"], frames=timing["samples"], fps=1000/timing["mean"],
                p99=timing["p99"], longest=timing["max"], real_time=data["meets_simulation_rate"],
                adapter=" · ".join(gpu.groups()), pace=data["realtime_ratio"])


def profiles(folder, binary, scenarios):
    rows = []
    for key, scene_hash in scenarios.items():
        pair = []
        for size in SIZES.values():
            base = folder / f"{key}-{size[1]}"
            info = read(base / "world-battle.manifest.json")
            data = read(base / "world-battle.analysis.json")
            row = check_profile(data, info, key, size, binary, scene_hash)
            require((base/"world-battle.analysis.md").stat().st_size, base)
            pair.append((row["ticks"], row["state"]))
            rows.append(row)
        require(len(set(pair)) == 1, f"{key} / different simulation states or tick counts")
    require(len({row["adapter"] for row in rows}) == 1, "different graphics adapters")
    return rows


def frame_timeline(rows, profile):
    """Match the start-to-start interval to the update at its start, as in the profiler."""
    previous = None
    samples = []
    by_tick = [None] * (profile["ticks"]+1)
    for row in rows:
        if previous is not None:
            span = (int(row["frame_start_ns"]) - int(previous["frame_start_ns"])) / 1e6
            tick = int(previous["tick"])
            require(0 <= tick < len(by_tick) and math.isclose(span, float(row["observed_frame_ms"]),
                    abs_tol=.000002, rel_tol=0) and span > 0, "frame interval")
            samples.append(span)
            current = by_tick[tick]
            if current is None:
                current = by_tick[tick] = [0., 0, 0]
            current[0] = max(current[0], round(span, 3))
            current[1] += 1
            current[2] = max(current[2], int(previous["live_waves"]))
        previous = row
    require(len(samples) == profile["frames"] and samples, "number of frame intervals")
    require(math.isclose(len(samples)*1000/sum(samples), profile["fps"], rel_tol=1e-6)
            and math.isclose(max(samples), profile["longest"], abs_tol=.000002), "frame times")
    return dict(by_tick=by_tick, over_50=sum(dt > 50 for dt in samples),
                within_budget=round(sum(dt <= 1000/60 for dt in samples)*100/len(samples), 2))


def curves(folder, tests):
    results = {}
    for test in tests:
        data = folder/test["id"]/"world-battle.csv"
        with data.open("r", encoding="utf-8-sig", newline="") as stream:
            results[test["id"]] = dict(**frame_timeline(csv.DictReader(stream), test), sha256=fingerprint(data))
    return results


def check_survey(folder, scene):
    record = read(folder/"build.json")
    report = read(folder/"manifest.json")
    require(report["scene"] == scene.name, folder)
    require(report["inputs"] == record["sources"], folder)
    require(report["inputs"][scene.relative_to(ROOT).as_posix()] == fingerprint(scene), scene)
    for base, hashes in [(ROOT, record["sources"]), (folder, record["outputs"])]:
        for relative, expected in hashes.items():
            path = (base/relative).resolve()
            require(path.is_relative_to(base) and fingerprint(path) == expected, path)
    require(fingerprint(folder/"survey.bin") == report["sha256"], folder)
    return dict(layers=len(report["fields"]), editable=len(report["editable"]), pack=report["sha256"])


def check_surface(folder, scene, exe, survey, base=None, *, views=None):
    report = read(folder/"proof.json")
    inputs = dict(scene=fingerprint(scene), exe=fingerprint(exe), survey=fingerprint(survey))
    if base:
        inputs["base"] = fingerprint(base)
    require(report["inputs"] == inputs and report["scene"] == scene.name, folder)
    require(report["look"] == "golden" and report["zone"] == (7 if base else 1), folder)
    require((folder/"index.html").stat().st_size, folder)
    shots = report["shots"]
    if views:
        require(list(shots) == list(views) and all(shots[k]["pose"] == list(VIEWS[k][1]) for k in views), folder)
        require(set(report["edit"]["fields"]) == {"grass", "moisture"}, folder)
    else:
        require(set(shots) == ({"top", "slope", "reverse"} if base else {"zone"}), folder)
    if base and not views:
        edit = report["edit"]
        require(set(edit["fields"]) == {"extinction_r", "extinction_g", "extinction_b", "mineral"}
                and 0 < edit["focus"] <= edit["cells"], folder)
    for name, info in shots.items():
        require(info["pixels"] == 1920*1080 and 0 <= info["changed"] <= info["pixels"], folder)
        for side in ("before", "after"):
            image = folder/side/f"{name}.png"
            require(fingerprint(image) == info[side] and png_size(image) == SIZES["gallery"], image)
            require(image.with_suffix(".preview.jpg").stat().st_size, image)
    require(any(s["changed"] > 0 for s in shots.values()), folder)
    return report


def check_seasons(folder, exe, base_hash):
    """Both packs must come from this precise base and use only editable herb masks."""
    expected = {"grass", "moisture"}
    for season in ("dry", "spring"):
        directory = folder/season
        check_survey(directory, SCENE)
        meta = read(directory/"season.json")
        require(meta["season"] == season and meta["scene"] == fingerprint(SCENE)
                and meta["base"] == base_hash and set(meta["fields"]) == expected
                and meta["generator"] == fingerprint(Path(__file__).with_name("world_growth.py")),
                directory/"season.json")
        for field in expected:
            mask = directory/"generated"/f"{field}.png"
            require(fingerprint(mask) == meta["fields"][field]["png"], mask)
    result = check_surface(folder, SCENE, exe, folder/"spring/survey.bin",
                           folder/"dry/survey.bin", views=SEASON_VIEWS)
    return result


def check_meter(folder, inputs):
    meter = read(folder/"meter.json")
    check_inputs(meter["inputs"], inputs, folder)
    errors = {"terrain": [], "fragment": []}
    for key in LOOKS:
        group = meter["looks"][key]
        require(not group["warnings"] and len(group["rows"]) == 6, folder/key)
        require(png_size(folder/key/"target.png") == (1280, 720), folder/key)
        for row in group["rows"]:
            for name in errors:
                errors[name].append(abs(row[name]["y"]-row["mesh"]["y"]))
    return {name: dict(mean=round(sum(values)/len(values), 2), peak=round(max(values), 2),
                       pairs=len(values)) for name, values in errors.items()}


def assemble(folder, exe):
    battle = SCENE.read_bytes()
    require((folder/"solo.ron").read_bytes() == solo_scene(battle), "solo deployment")
    require((folder/"frontline.ron").read_bytes() == frontline_scene(battle), "battle deployment")
    inputs = {p.name: fingerprint(p) for p in (exe, SCENE, folder/"solo.ron", folder/"frontline.ron")}

    def pair(scene):
        return {key: inputs[key] for key in (exe.name, scene)}

    clean = pair("solo.ron")
    main = pair(SCENE.name)
    movies = {name: check_movie(folder/"film", name, scene) for name, scene in
              [("landscape", clean), ("battle", pair("frontline.ron"))]}
    gallery = check_gallery(folder/"gallery", main, SIZES["gallery"], LOOKS, folder/"film/battle")
    large = check_gallery(folder/"4K", main, SIZES["4K"], ["golden", "dusk"])
    tests = profiles(folder/"performance", inputs[exe.name],
                     {"zone7": inputs[SCENE.name], "front": inputs["frontline.ron"]})
    timelines = curves(folder/"performance", tests)
    meters = check_meter(folder/"meter", clean)
    repeat = read(folder/"revisit/revisit.json")
    check_inputs(repeat["inputs"], clean, "revisit")
    require(not repeat["failures"] and repeat["dimensions"] == list(SIZES["4K"])
            and repeat["aa"] == "spatial" and repeat["max_fraction"] <= .0001, "revisit")
    pairs = repeat["pairs"]
    require(any(p["hold"] for p in pairs) and any(not p["hold"] for p in pairs), "revisit")
    require(all(p["pixels"] == 3840*2160 and p["changed"] <= p["pixels"]*.0001 for p in pairs), "revisit")
    returns = dict(count=len(pairs), peak=max(p["changed"] for p in pairs), pixels=pairs[0]["pixels"])
    motion = {}
    for name in ("steppe", "basin"):
        report = read(folder / "motion" / name / "motion.json")
        check_inputs(report["inputs"], clean, name)
        require(report["cameras"]["f000"] == list(VIEWS[name][1])
                and report["reference"]["dimensions"] == list(SIZES["4K"]), name)
        motion[name] = {aa: {k: report["measurements"][aa][k]
                             for k in ("temporal_error", "detail_ratio", "luma_error")}
                        for aa in ("spatial", "temporal")}
    maps = {name: check_survey(folder/"maps"/name, scene) for name, scene in
            [("proving-ground", SCENE), ("alpine", ROOT/"data/range-alpine-pass.ron")]}
    require(maps["proving-ground"]["pack"] == fingerprint(ROOT/"data/asset-studio/world/range-ground.bin"),
            "map shipped with the game")
    proof = dict(quarry=check_surface(folder/"proof/quarry", SCENE, exe, folder/"proof/clear/survey.bin",
                                      folder/"maps/proving-ground/survey.bin"),
                 alpine=check_surface(folder/"proof/alpine", ROOT/"data/range-alpine-pass.ron", exe,
                                      folder/"maps/alpine/survey.bin"))
    if (folder/"seasons").is_dir():
        proof["seasons"] = check_seasons(folder/"seasons", exe, maps["proving-ground"]["pack"])
    if (folder/"materials/index.json").exists():
        proof["materials"] = check_materials(folder/"materials")
    if (folder/"water/water.json").exists():
        key = read(folder/"maps/proving-ground/manifest.json")["ground_key"]
        proof["water"] = check_water(folder/"water", inputs[SCENE.name], key)
    if (folder/"contact").is_dir():
        proof["contact"] = check_contact(folder/"contact", main)
    if (folder/"action/motion.json").exists():
        motion["battle"] = check_action(folder, pair("frontline.ron"))
    output = folder.relative_to(ROOT).as_posix() if folder.is_relative_to(ROOT) else None
    return dict(output=output, inputs=inputs, gallery=gallery, large=large, movies=movies, profiles=tests, proof=proof,
                meter=meters, revisit=returns, motion=motion, maps=maps,
                scale=check_scale(folder/"scale", exe), timelines=timelines)


def build(folder, exe, verify=False):
    data = assemble(folder, exe)
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    marker = "/*REVIEW*/{}"
    require(template.count(marker) == 1, "review template")
    packed = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    page = template.replace(marker, packed.replace("<", "\\u003c"))
    finish([(folder/"review.json", (json.dumps(data, indent=2, ensure_ascii=False)+"\n").encode()),
            (folder/"index.html", page.encode())], verify=verify)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--verify", action="store_true", help="Check all inputs and outputs without writing")
    args = parser.parse_args()
    build(args.out.resolve(), args.exe.resolve(strict=True), args.verify)
