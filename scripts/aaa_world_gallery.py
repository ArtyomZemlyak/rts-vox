"""Capture native world views and publish a self-contained biome gallery."""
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
from uuid import uuid4

if __package__:
    from . import proving_ground
else:
    import proving_ground


ROOT = Path(__file__).resolve().parents[1]
BLAST = ROOT / "target/release/blast.exe"
PACK = ROOT / "assets/packs/terrain_pbr.vpak"
OUTPUT = Path("D:/rts-vox-aaa-20261219/World-Biomes-Gallery.html")
LIMIT = 5_000_000


@dataclass(frozen=True)
class Scene:
    slug: str
    title: str
    biome: str
    caption: str
    zone: int | None
    # world_bindings::witness reads eye XYZ, target XYZ and orthographic
    # height (zero selects perspective). Each pair shares one camera.
    camera: tuple[int, ...]
    looks: tuple[str, ...] = ("golden", "dusk")

    @property
    def path(self):
        return ROOT / "data" / f"range-{self.slug}.ron"


SCENES = (
    # The lower village backs onto the pine stand at X 4260–4740, Z 3450–3900.
    Scene("alpine-pass", "Alpine Pass", "Conifer forest",
          "Follow the stepped roofs to the pines behind the lower village.",
          3, (4930, 445, 3050, 4680, 308, 3340, 0)),
    # North settlement, looking into the south doors of the large hangar.
    Scene("quarries", "Quarries", "Industrial valley",
          "Compare the light along the roof ribs and across the loading yard.",
          3, (5160, 443, 6920, 5420, 304, 7230, 0)),
    # Just behind the firing line, looking over the bays towards the rock face.
    Scene(proving_ground.SLUG, "Proving Ground · Полигон", "Military range",
          "Follow the three firing lanes from the concrete apron to the armoured targets under the ridge.",
          1, (5670, 495, 3160, 5590, 292, 3920, 0)),
    # The kilometre layout has no named zones. Frame the masonry tower and square.
    Scene("kamenets-km", "Kamenets", "Fortress town",
          "The last light catches the masonry around the town square.",
          None, (4530, 730, 5590, 4990, 275, 4890, 535), ("dusk",)),
    Scene("caldera", "Caldera", "Volcanic rock",
          "Low sunlight picks out the terraces of the basalt quarry.",
          3, (4830, 175, 8460, 4590, 73, 8850, 0), ("golden",)),
)


def capture(scene, look, directory):
    directory.mkdir()
    # blast's paused branch waits for distant columns, streaming and gas,
    # requests 0000.png once, then drains the asynchronous writer for 35 frames.
    # Ordinary --shots would not reach 00-ready within five simulation frames.
    scene_path, extra = scene.path, []
    if scene.slug == proving_ground.SLUG:
        # The renderer's built-in table predates this map. Use the same
        # checked owners as the distributed .bin for both light settings.
        folder = directory.parent / "world-kit"
        if not folder.exists():
            proving_ground.external_kit(folder)
        scene_path = folder / "solo.ron"
        extra = ["--world-kit", folder / "manifest.json"]
    cmd = [BLAST, "--scene", scene_path, "--capture", directory, "--paused",
           "--frames", "5", "--window", "1920,1080", "--profile-background",
           "--fps-limit", "200", "--compute-workers", "2", "--nav-workers", "2",
           "--physics-workers", "2", "--view", "overview", "--look", look, *extra]
    if scene.zone is not None:
        cmd += ["--zone", str(scene.zone)]
    env = dict(os.environ, RAYON_NUM_THREADS="2", RTS_VOX_MODEL="mesh",
               RTS_VOX_WORLD_CAMERA=",".join(map(str, scene.camera)))
    for key in ("RTS_VOX_FX_SHOTS", "RTS_VOX_WORLD_INSPECT"):
        env.pop(key, None)
    log = directory / "blast.log"
    print(f"Capturing {scene.title} / {look}  ({log})", flush=True)
    with log.open("wb") as stream:
        subprocess.run(cmd, cwd=ROOT, env=env, check=True, timeout=600,
                       stdout=stream, stderr=subprocess.STDOUT)
    png = directory / "0000.png"
    if not png.is_file():
        raise RuntimeError(f"Missing paused capture {png}, see {log}")
    with png.open("rb") as stream:
        header = stream.read(24)
    if header != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + struct.pack(">II", 1920, 1080):
        raise ValueError(f"Expected a 1920x1080 PNG at {png}, see {log}")
    bound = False
    with log.open("rb") as stream:
        for line in stream:
            if b"Ignoring invalid terrain PBR pack" in line or line.startswith(b"world-kit "):
                raise RuntimeError(f"Renderer rejected a world asset, see {log}")
            if b"WORLD_KIT " in line and b'"hangar"' in line and b'"door"' in line:
                bound = True
    if scene.slug == proving_ground.SLUG and not bound:
        raise RuntimeError(f"Missing proving ground architecture, see {log}")
    return png


def previews(paths):
    subprocess.run([sys.executable, "-B", ROOT / "scripts/image-preview.py",
                    "--max-dimension", "1600", *paths.values()],
                   cwd=ROOT, check=True, timeout=300)
    images = {}
    for key, path in paths.items():
        raw = path.with_suffix(".preview.jpg").read_bytes()
        if not raw.startswith(b"\xff\xd8") or not raw.endswith(b"\xff\xd9"):
            raise ValueError(f"Invalid JPEG preview for {path}")
        images[key] = raw
    for scene in SCENES:
        if (len(scene.looks) == 2 and (scene.slug, "golden") in images
                and images[scene.slug, "golden"] == images[scene.slug, "dusk"]):
            raise ValueError(f"Identical Golden and Dusk frames for {scene.title}")
    return images


PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>World biomes · RTS VOX</title>
<style>
*{box-sizing:border-box}body{margin:auto;padding:0 4vw 6vw;max-width:1700px;background:#0e1516;
color:#f3f2e9;font:16px/1.5 system-ui,sans-serif}header{padding:5vw 0 3vw}
h1,h2,p{margin:0}h1,h2{font-weight:500;letter-spacing:-.045em;line-height:1.13}
h1{font-size:clamp(44px,7vw,110px);margin:12px 0}h2{font-size:clamp(28px,3vw,54px)}
small,.badge,.label{font:600 12px/1.4 monospace;text-transform:uppercase;letter-spacing:.13em}
small{color:#99ceba}p{color:#b4c2c1;margin-top:8px}main{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:36px 22px}
article{border-top:1px solid #374446;padding-top:20px}.pair{grid-column:1/-1}
.heading,footer{display:flex;gap:12px;align-items:center;flex-wrap:wrap}
.badge{padding:4px 10px;border:1px solid #506963;color:#b1d6c9;border-radius:20px}
.view{position:relative;aspect-ratio:16/9;margin:18px 0 12px;overflow:hidden;border-radius:6px;background:#182324}
img{display:block;width:100%;height:auto}.view img{position:absolute;inset:0}
.framed{position:absolute;inset:0;overflow:hidden}.view .framed img{width:140%;left:-20%;top:-10%}
.pair .dusk{clip-path:inset(0 0 0 var(--split,50%))}
.label{position:absolute;top:12px;left:12px;background:#0b141ad9;padding:5px 10px;color:#ffcf91;border-radius:3px}
.label.dusk-tag{color:#bfd4ff;left:auto;right:12px}
input{position:absolute;inset:0;width:100%;height:100%;opacity:0;margin:0;cursor:ew-resize}
.divider{position:absolute;left:var(--split,50%);top:0;bottom:0;width:2px;background:#fff;pointer-events:none}
.divider:after{content:'↔';position:absolute;top:50%;transform:translate(-50%,-50%);border-radius:50%;
background:#fff;color:#152121;width:40px;text-align:center;font:24px/40px system-ui}
button{background:#1b282b;border:1px solid #3b5054;color:inherit;padding:7px 14px;cursor:pointer;font:inherit;border-radius:5px}
button:hover,button[aria-pressed=true]{color:#102020;background:#c9e6db}
button:focus-visible,.view:focus-within{outline:3px solid #f7bb79;outline-offset:3px}
.expand{margin-left:auto}dialog{border:0;background:#101819;padding:12px;color:inherit;width:min(98vw,156vh)}
dialog::backdrop{background:#050a0bed}dialog .view{margin:0}
dialog footer{margin-bottom:10px}dialog button{margin-left:auto}
@media(max-width:760px){main{grid-template-columns:1fr}header{padding:36px 0}footer{gap:5px}
button{font-size:14px;padding:7px 9px}.label,.badge{font-size:10px}.divider:after{width:30px;font:18px/30px system-ui}}
</style></head>
<body><header><small>RTS VOX &nbsp; / &nbsp; Field notes &nbsp; 13</small>
<h1>World biomes</h1><p>Drag the divider to trace the change from golden light to dusk across five landscapes.</p>
</header><main>__CARDS__</main>
<dialog aria-label="Enlarged frame"><footer><span></span><button>Close ×</button></footer></dialog>
<script>
const viewer = document.querySelector('dialog');
viewer.querySelector('button').onclick = () => viewer.close();
for (const card of document.querySelectorAll('article')) {
  const slider = card.querySelector('input'), choices = card.querySelectorAll('[data-value]');
  function show(value) {
    slider.value = value;
    view.style.setProperty('--split', value + '%');
    slider.setAttribute('aria-valuetext', value + '% Golden, ' + (100-value) + '% Dusk');
    for (const button of choices) button.setAttribute('aria-pressed', button.dataset.value === slider.value);
    view.querySelector('.divider').hidden = value == 0 || value == 100;
    view.querySelector('.golden-tag').hidden = value < 20;
    view.querySelector('.dusk-tag').hidden = value > 80;
  }
  const view = card.querySelector('.view');
  if (slider) {
    slider.oninput = () => show(slider.value);
    for (const button of choices) button.onclick = () => show(button.dataset.value);
    show(50);
  }
  card.querySelector('.expand').onclick = () => {
    viewer.querySelector('span').textContent = card.querySelector('h2').textContent;
    const placeholder = document.createElement('div');
    placeholder.className = 'view';
    view.replaceWith(placeholder);
    viewer.classList.toggle('pair', Boolean(slider));
    viewer.append(view);
    viewer.onclose = () => placeholder.replaceWith(view);
    viewer.showModal();
  };
}
</script></body></html>"""


def gallery(images):
    cards = []
    for number, scene in enumerate(SCENES, 1):
        pair = len(scene.looks) == 2
        title = escape(scene.title)
        cards.append(f'<article class="{"pair" if pair else "single"}"><div class="heading">'
                     f'<small>{number:02}</small><h2>{title}</h2><span class="badge">{escape(scene.biome)}</span>'
                     f'</div><p>{escape(scene.caption)}</p><div class="view">')
        for look in scene.looks:
            data = b64encode(images[scene.slug, look]).decode("ascii")
            alt = f'{title} · {look.title()}'
            if scene.slug == proving_ground.SLUG:
                # The range HUD occupies the edges. Clip inside each layer
                # so the divider stays aligned at every slider position.
                cards.append(f'<div class="framed {look}"><img alt="{alt}" src="data:image/jpeg;base64,{data}"></div>')
            else:
                cards.append(f'<img class="{look}" alt="{alt}" src="data:image/jpeg;base64,{data}">')
        for look in scene.looks:
            cards.append(f'<span class="label {look}-tag">{look.title()}</span>')
        if pair:
            cards.append(f'<div class="divider"></div><input type="range" min="0" max="100" value="50" '
                         f'aria-label="{title} · Golden share">')
        cards.append('</div><footer>')
        if pair:
            cards.append('<button data-value="100">Golden</button><button data-value="50">Split</button>'
                         '<button data-value="0">Dusk</button>')
        cards.append('<button class="expand">Enlarge ↗</button></footer></article>')
    return PAGE.replace("__CARDS__", "".join(cards)).encode("utf-8")


def sized_gallery(images):
    page = gallery(images)
    if len(page) < LIMIT:
        return page
    # Measure the complete page including base64. Only the embedded copies
    # are resized, always starting again from the original preview.
    from PIL import Image
    for width, quality in ((1920, 90), (1920, 84), (1600, 82), (1280, 78), (960, 68)):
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


def main(output=OUTPUT):
    for path in (BLAST, *(scene.path for scene in SCENES)):
        if not path.is_file():
            raise FileNotFoundError(path)
    with PACK.open("rb") as stream:
        if stream.read(24) != struct.pack("<4s5I", b"TPBR", 1, 12, 1024, 1024, 0):
            raise ValueError("Rebuild the 1024px terrain pack with world_pbr_pack.py --offline first")
    work = output.parent / "phase13-world-gallery"
    work.mkdir(parents=True, exist_ok=True)
    # Inherit the output directory's Windows ACL. A file moved from a
    # private mkdtemp directory otherwise retains its restricted ACL.
    run = work / f"shots-{uuid4().hex}"
    run.mkdir()
    paths = {(s.slug, look): capture(s, look, run / f"{s.slug}-{look}")
             for s in SCENES for look in s.looks}
    page = sized_gallery(previews(paths))
    proving_ground.publish(output, page)
    print(f"{output} ({len(paths)} frames, {len(page):,} bytes)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUTPUT)
    main(parser.parse_args().out.resolve())
