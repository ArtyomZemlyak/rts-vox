import argparse
import json
import runpy

from assemble import HERE, PITCH, SIZES, out, paths
from compare import preview, write_page
from demo import CLIENT, ZOOM, capture
from projection import directory, modes


def shots():
    for name in SIZES:
        key = name + "-oblique"
        for state in ("model", "damage"):
            src = directory / (key + (".ron" if state == "model" else "-damage.bin"))
            capture(
                (out / CLIENT).resolve(),
                src,
                directory / (key + "-" + state),
                str(ZOOM[name]),
            )
            print(name, state, flush=True)


def page():
    gallery = runpy.run_path(str(HERE.parent / "build.py"))
    gallery["VOL"].mkdir(parents=True, exist_ok=True)
    records = {}
    for name in SIZES:
        src = paths(name)[0]
        art = {
            k: preview(src.with_stem(src.stem + suffix), 960)
            for k, suffix in (
                ("auto", ""),
                ("depth", "-depth"),
                ("range", "-range"),
                ("plans", "-rooms"),
            )
        }
        for state in ("model", "damage"):
            art[state] = preview(
                directory / (name + "-oblique-" + state) / "0000.png", 1440
            )
        models = {}
        for i, mode in enumerate(modes, 1):
            key = name + "-" + mode
            gallery["body"](key, directory / (key + ".ron"))
            m = gallery["bundles"][key]
            stats = json.loads((directory / (key + ".json")).read_text())
            assert stats["solid"] == m["count"]
            m.update(stats)
            if name == "link":
                x, _, z = m["parts"][0]["size"]
                m["pivot"] = [x // 2, z // 2]
            models[str(i)] = m
        assert all(m["fit"] == models["1"]["fit"] for m in models.values())
        stats = models["5"]
        reg = stats["projection"]["registration"]
        rejected = [
            title
            for key, title in [
                ("front", "спереди"),
                ("top", "сверху"),
                ("side", "сбоку"),
            ]
            if not stats["projection"]["views"][key]["accepted"]
        ]
        verdict = "Вариант 5. "
        if rejected:
            verdict += (
                "Глубина "
                + ", ".join(rejected)
                + " исключена из-за противоречий с объёмом. "
            )
        if not reg["section"]["accepted"]:
            verdict += (
                "Контур разреза расходится с рисунком. Использованы исходные сечения."
            )
        else:
            verdict += f"После сверки разреза с планами освобождено ячеек в центральном сечении — {stats['section_removed']}."
        verdict += " Внешние проекции и полости проверены в движке."
        records[name] = {
            "models": models,
            "art": art,
            "pitch": PITCH[name],
            "verdict": verdict,
        }
    write_page(records, "projection")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--capture", action="store_true")
    if parser.parse_args().capture:
        shots()
    page()
