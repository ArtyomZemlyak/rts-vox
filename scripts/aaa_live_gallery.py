"""Stage Phase 11 RON scenes and photograph them with the release renderer."""
from __future__ import annotations

import argparse
from base64 import b64encode
from dataclasses import dataclass
from html import escape
from io import BytesIO
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
BLAST = ROOT / "target/release/blast.exe"
OUTPUT = Path("D:/rts-vox-aaa-20261219")
LIMIT = 5_000_000


@dataclass(frozen=True)
class Scene:
    slug: str
    title: str
    side: int
    zoom: float
    # Absolute world coordinates (100 mm) and clockwise quarter turns.
    units: tuple[tuple[str, int, int, int], ...]
    shields: tuple[tuple[int, int, int], ...] = ()
    battle: bool = False

    @property
    def looks(self):
        return ("dusk",) if self.battle else ("golden", "dusk")


# The overview looks from -X, +Z. Stagger the ranks in screen space, with
# the smallest silhouettes nearest the lens and room above the tall walker.
SCENES = (
    Scene("titans-parade", "Titans on the ridge", 1280, 1.48, (
        ("Walker04", 600, 524, 2), ("Spider", 890, 736, 2),
        ("Commander", 495, 820, 2), ("Strider", 632, 900, 2),
        ("Iris", 310, 623, 2), ("Meridian", 754, 876, 2),
    )),
    Scene("flagship-armada", "Flagship armada", 1024, .99, (
        ("Crawler", 345, 353, 2), ("Fumarole", 539, 411, 2),
        ("LightningTank", 680, 479, 2), ("EidolonTank", 756, 612, 2),
        ("EclipseT1", 248, 498, 2), ("BehemothT3", 395, 562, 2),
        ("NimbusT4", 549, 632, 2), ("AegisVortexT1", 681, 697, 2),
    )),
    Scene("citadel-industrial", "The industrial citadel", 1536, 1.88, (
        ("KilFactoryT4", 528, 400, 0), ("KilFactoryT3", 902, 440, 0),
        ("PowerPlantT3", 1220, 541, 0), ("PowerPlantT2", 870, 690, 0),
        ("PowerPlantT1", 1150, 795, 0), ("GrebenStorage", 438, 703, 0),
        ("NuclearSilo", 672, 722, 0), ("Base", 650, 930, 0),
        ("KupelT4", 415, 940, 0), ("PryahaT4", 867, 1010, 0),
        ("RazlomT3", 1082, 1010, 0),
    ), ((650, 930, 85), (415, 940, 96), (867, 1010, 94))),
    # Same contact distances, opposing headings and offset lanes as all4-battle.ron.
    Scene("live-battle-dusk", "First contact", 768, 1.23, tuple(
        (kind, x, z + dz, yaw)
        for x, dz, yaw in ((215, 0, 0), (553, 20, 2))
        for kind, z in zip(("EclipseT1", "AegisVortexT1", "BehemothT3", "NimbusT4"),
                           (250, 334, 422, 516))
    ), ((215, 334, 61), (553, 354, 61)), battle=True),
)


# The overview camera fits every block, even a flush slab. The pours keep
# the centre of the original projected bounds for the (-155,250,320) view.
# Across-screen and forward distances are proportional to 64x+31z and
# 31x-64z respectively. A single square would recenter the shot on the map.
APRON = {
    # Bounds are relative to the centre, in dm. Each row is a contiguous
    # pour (left, right, back, front), with the service edge stepped around
    # the formation. The exposed margins are compacted gravel.
    "titans-parade": (
        (-507, -360, -512, 54), (-360, -218, -512, 126),
        (-218, -181, -512, 196), (-181, -142, -512, 214),
        (-142, -60, -512, 232),
        (-60, 44, -512, 272), (44, 178, -512, 322),
        (178, 294, -512, 386), (294, 386, -512, 444),
        (386, 512, -512, 484),
    ),
    "flagship-armada": (
        (-361, -350, -384, 336), (-350, -264, -384, 342),
        (-264, 384, -384, 377),
    ),
    "citadel-industrial": (
        (-640, -498, -630, 82), (-498, -396, -630, 152),
        (-396, -306, -630, 216), (-306, -160, -630, 244),
        (-160, -16, -630, 314), (-16, 136, -630, 384),
        (136, 288, -630, 458), (288, 400, -630, 532),
        (400, 541, -582, 586), (541, 623, -528, 640),
    ),
    "live-battle-dusk": (
        (-375, -366, -358, 384), (-366, 376, -378, 384),
        (376, 384, -376, 384),
    ),
}


def scenario(scene: Scene) -> str:
    side = scene.side
    centre = side // 2
    cells = side // 64
    # A level deployment area with a stepped escarpment beyond the formations.
    heights = []
    materials = []
    for z in range(cells):
        for x in range(cells):
            rim = min(x, z, cells - x - 1, cells - z - 1)
            heights.append(80 if scene.battle else (48, 64, 80)[min(rim, 2)])
            materials.append(8 if scene.battle or rim >= 2 else 6)
    # RangeHeightfield accepts natural materials only. Replace the top voxel
    # of the plateau with a flush concrete pour, leaving the rock rim exposed.
    apron = [
        f"        (min:({centre+left},79,{centre+back}),max:({centre+right},80,{centre+front}),material:2),"
        for left, right, back, front in APRON[scene.slug]
    ]
    trees = "" if scene.battle else (
        f"(min:(96,96),max:({side-96},184),density:35,fade_at_edge:true),"
        f"(min:({side-182},212),max:({side-96},{side-168}),density:28,fade_at_edge:true)"
    )
    units = []
    for kind, x, z, yaw in scene.units:
        allied = "false" if scene.battle and yaw == 2 else "true"
        units.append(f"        (kind:{kind},at:({x},80,{z}),allied:{allied}),")
    shields = [f"(at:({x},80,{z}),radius:{r})" for x, z, r in scene.shields]
    # The model-free gun and target also participate in overview_frame's fit.
    # Include the upper silhouette in the fit, which otherwise uses voxel counts.
    top, back = {"titans-parade": (458, 220), "citadel-industrial": (360, 312)}.get(
        scene.slug, (135, 0))
    return f"""(
    size:({side},{512 if top > 320 else 320},{side}),ground_level:80,
    battle:true,endless_battle:true,idle_enemies:false,
    gun_point:true,gun:({centre-70},80,{centre}),target:({centre+back//2},{top},{centre-back}),
    airburst_on_target:false,clear_min:(32,32),clear_max:(80,80),
    procedural_relief:false,authored_surface:true,forest_regions:Some([{trees}]),
    heightfield:Some((origin:(0,0),cell:64,size:({cells},{cells}),
        heights:{heights},materials:{materials})),
    units:[
{chr(10).join(units)}
    ],
    unit_yaws:{[u[3] for u in scene.units]},
    shields:[{','.join(shields)}],
    blocks:[
{chr(10).join(apron)}
    ],power_milli:[1000],unit_resistance:180,
)
"""


def capture(scene, look, ron, directory):
    directory.mkdir()
    cmd = [BLAST, "--scene", ron, "--shots", directory, "--window", "1920,1080",
           "--profile-background", "--fps-limit", "200", "--compute-workers", "2",
           "--nav-workers", "2", "--physics-workers", "2", "--view", "overview",
           "--zoom", str(scene.zoom), "--look", look, "--frames", "90" if scene.battle else "35"]
    env = dict(os.environ, RAYON_NUM_THREADS="2", RTS_VOX_MODEL="mesh")
    env.pop("RTS_VOX_FX_SHOTS", None)
    if scene.battle:
        cmd += ["--ai-vs-ai", "--start-battle"]
        # fire/timeline.rs labels contact and exchange relative to the first
        # actual Blast. Ordinary --shots would stop before the 90th-frame image.
        env["RTS_VOX_FX_SHOTS"] = "battle"
    log = directory / "blast.log"
    print(f"Capturing {scene.slug} / {look}  ({log})", flush=True)
    with log.open("wb") as stream:
        subprocess.run(cmd, check=True, cwd=ROOT, env=env, timeout=300,
                       stdout=stream, stderr=subprocess.STDOUT)
    pngs = sorted(directory.glob("*.png"))
    if not pngs:
        raise RuntimeError(f"No screenshots produced, see {log}")
    for png in pngs:
        with png.open("rb") as stream:
            header = stream.read(24)
        if (header[:8] != b"\x89PNG\r\n\x1a\n" or header[16:24] != struct.pack(">II", 1920, 1080)):
            raise ValueError(f"Expected a 1920x1080 PNG at {png}")
    subprocess.run([sys.executable, "-B", ROOT / "scripts/image-preview.py", *pngs],
                   cwd=ROOT, check=True, timeout=180)
    stages = ("04-exchange", "03-contact", "05-dust", "02-flight") if scene.battle else ("00-ready",)
    for stage in stages:
        if directory / f"{stage}.png" in pngs:
            return (directory / f"{stage}.preview.jpg").read_bytes()
    raise RuntimeError(f"Missing {'blast event' if scene.battle else 'ready frame'}, see {log}")


PAGE = """<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Field studies · RTS VOX</title>
<style>
*{box-sizing:border-box}body{margin:auto;max-width:1800px;padding:0 4vw 5vw;background:#101517;color:#edf0e9;
font:16px/1.5 system-ui,sans-serif}header{padding:5vw 0 2vw}small,figcaption,.index{font:600 12px monospace;
letter-spacing:.14em;text-transform:uppercase;color:#acbdbb}h1,h2{margin:0;letter-spacing:-.04em;font-weight:500}
h1{font-size:clamp(42px,6vw,104px)}h2{font-size:clamp(26px,3vw,48px)}
nav{position:sticky;top:0;z-index:1;background:#101517f5;display:flex;align-items:center;padding:12px 0;
border-block:1px solid #354142;gap:6px}nav small{margin-right:auto}button{background:none;border:0;
color:inherit;font:inherit;cursor:pointer;padding:0}nav button,dialog button{padding:8px 14px;border-radius:4px}
button[aria-pressed=true],dialog button{background:#e4e9e3;color:#101517}button:focus-visible{outline:2px solid #ffc781}
section{padding:3vw 0;border-bottom:1px solid #354142}.index{color:#ffbf7b}p{margin:4px 0 22px;color:#acbdbb}
.pair{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px}figure{margin:0}
figure button,img{display:block;width:100%}figure button{cursor:zoom-in}figcaption{padding:12px 0;color:#ffbf7b}
.dusk figcaption{color:#a7cafd}body[data-look=golden] .pair .dusk,body[data-look=dusk] .pair .golden{display:none}
body:not([data-look=both]) .pair{display:block}dialog{border:none;background:none;max-width:98vw;padding:0}
dialog::backdrop{background:#070b0def}dialog img{max-height:88vh;object-fit:contain}dialog button{margin:0 0 8px}
@media(max-width:680px){nav small{display:none}nav{justify-content:center}nav button{font-size:14px}
section{padding:28px 0}.pair{gap:6px}figcaption{font-size:10px}}
</style>
<body data-look="both"><header><small>RTS VOX &nbsp; / &nbsp; 11 &nbsp; + &nbsp; In-game photography</small>
<h1>Field studies</h1>Three formations in two lights, followed by a live engagement. Select a frame to enlarge it.</header>
<nav aria-label="Lighting comparison"><small>Lighting</small>
<button data-look="both" aria-pressed="true">Side by side</button>
<button data-look="golden" aria-pressed="false">Golden</button>
<button data-look="dusk" aria-pressed="false">Dusk</button></nav>
<main>__SCENES__</main>
<dialog aria-label="Enlarged frame"><button>Close ×</button><img alt=""></dialog>
<script>
const filters = document.querySelectorAll('nav button'), viewer = document.querySelector('dialog');
for (const tab of filters) tab.onclick = () => {
  document.body.dataset.look = tab.dataset.look;
  for (const other of filters) other.setAttribute('aria-pressed', String(other === tab));
};
for (const frame of document.querySelectorAll('figure button')) frame.onclick = () => {
  const photo = viewer.querySelector('img');
  photo.src = frame.firstElementChild.src;
  photo.alt = frame.firstElementChild.alt;
  viewer.showModal();
};
viewer.onclick = () => viewer.close();
</script></body></html>"""


def gallery(images):
    sections = []
    for number, scene in enumerate(SCENES, 1):
        names = " · ".join(dict.fromkeys(u[0] for u in scene.units))
        layout = "single" if scene.battle else "pair"
        sections.append(f'<section><span class="index">{number:02} / 04</span>'
                        f'<h2>{escape(scene.title)}</h2><p>{escape(names)}</p><div class="{layout}">')
        for look in scene.looks:
            data = b64encode(images[scene.slug, look]).decode("ascii")
            label = look.title() + (" · AI vs AI" if scene.battle else "")
            sections.append(f'<figure class="{look}"><button><img width="1920" style="height:auto" '
                            f'alt="{escape(scene.title)} — {label}" src="data:image/jpeg;base64,{data}">'
                            f'</button><figcaption>{label}</figcaption></figure>')
        sections.append("</div></section>")
    return PAGE.replace("__SCENES__", "".join(sections)).encode("utf-8")


def sized_gallery(images):
    page = gallery(images)
    if len(page) < LIMIT:
        return page
    # Keep the original previews untouched. Only recompress the embedded copies
    # when the actual HTML (including base64 overhead) exceeds the budget.
    from PIL import Image
    for width, quality in ((1920, 88), (1600, 85), (1440, 81), (1280, 76), (960, 68)):
        smaller = {}
        for key, raw in images.items():
            buf = BytesIO()
            with Image.open(BytesIO(raw)) as im:
                im.thumbnail((width, width), Image.Resampling.LANCZOS)
                im.save(buf, "JPEG", quality=quality, optimize=True)
            smaller[key] = buf.getvalue()
        page = gallery(smaller)
        if len(page) < LIMIT:
            return page
    raise ValueError("Gallery exceeds 5 MB")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skip-captures", action="store_true", help="Write only the four RON files")
    args = parser.parse_args()
    work = OUTPUT / "phase11-live-gallery"
    scenes = work / "scenes"
    scenes.mkdir(parents=True, exist_ok=True)
    for scene in SCENES:
        (scenes / f"{scene.slug}.ron").write_bytes(scenario(scene).encode("ascii"))
    print(f"Staged {len(SCENES)} scenes in {scenes}", flush=True)
    if args.skip_captures:
        return
    if not BLAST.is_file():
        raise FileNotFoundError(BLAST)
    # An interrupted or previous build must never supply a frame to a new run.
    run = Path(tempfile.mkdtemp(prefix="shots-", dir=work))
    images = {(s.slug, look): capture(s, look, scenes / f"{s.slug}.ron", run / f"{s.slug}-{look}")
              for s in SCENES for look in s.looks}
    page = sized_gallery(images)
    destination = OUTPUT / "Live-Game-Gallery.html"
    temporary = run / "gallery.tmp"
    temporary.write_bytes(page)
    temporary.replace(destination)
    print(f"{destination} ({len(images)} frames, {len(page):,} bytes)")


if __name__ == "__main__":
    main()
