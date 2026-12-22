"""Build a standalone interactive HTML PBR Showcase (`AAA-Showcase.html`) for VXM2 units.

Features:
1. Single shared active WebGL2 PBR renderer (Three.js r170, telephoto 20° FOV, AgX,
   outdoor daylight sky-dome PMREM IBL matching `blast.exe` color temperature,
   `EffectComposer` + `UnrealBloomPass` + `OutputPass` HDR Bloom, genuine BC7/BC5-decoded
   textures from `model.vxm` packed losslessly via `EXT_texture_webp`, lazy `2048²`
   `burned()` on demand, and LRU GPU model mount/dispose keeping VRAM at ~1 model instead of 4×!).
2. Side-by-side comparison: User Concept Art vs. Multi-Angle Live In-Game `blast.exe` RTX 5090
   Captures (Pristine 3/4, Rear/Flank 3/4, and Honest Voxel Combat Destruction).
3. Click-to-expand lightbox for inspecting every screenshot & concept sheet in detail.
"""
from __future__ import annotations

import argparse
import base64
from io import BytesIO
import json
import html as markup
import struct
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image

from aaa_recipe import MAPS, verify_manifest


def _b64_uri(path_str: str | Path | None, mime: str) -> str:
    if not path_str:
        return ""
    path = Path(path_str)
    if not path.is_file():
        raise FileNotFoundError(path)
    data = base64.b64encode(path.read_bytes()).decode("ascii")
    return f"data:{mime};base64,{data}"


def _bundle(source: str, web_root: Path) -> str:
    """Bundle local modules at build time. The delivered HTML needs no network."""
    modules = web_root / "node_modules"
    version = json.loads((modules / "three/package.json").read_text(encoding="utf-8"))["version"]
    if version != "0.170.0":
        raise ValueError(f"Expected Three.js r170, got {version}")
    license_text = (modules / "three/LICENSE").read_text(encoding="utf-8")
    bundle = subprocess.run(
        ["node", "node_modules/esbuild/bin/esbuild", "--bundle", "--minify", "--format=iife",
         "--platform=browser", "--target=es2020", "--legal-comments=inline"],
        cwd=web_root, input=source, stdout=subprocess.PIPE, encoding="utf-8", check=True,
    ).stdout
    return f"/*! {license_text} */\n{bundle}"


CAPTIONS = {"clean":"Целая модель · вид спереди", "rear":"Корма", "duel":"Дуэль", "ready":"Исходная позиция",
            "scene_break":"Разрушение · центральный удар",
            "damage_mesh":"Сетка повреждений · привязка к вокселям",
            "breach":"Студийный разрез · локальное разрушение",
            "cells":"F3 · Воксели", "grid":"F4 · Сетка", "break":"Момент разрушения",
            "after6":"Через 6 тиков", "after180":"Через 180 тиков", "cold":"Остывший остов",
            "survival":"Повреждённая машина · ядро цело",
            "impact":"Попадание", "rot90":"Проверка наведения", "legacy":"Игровой кадр"}


def slots(entry):
    result = dict(entry.get("slots", {}))
    for key, slot in (("pristine","clean"),("rear","rear"),("combat","duel"),("f3","legacy")):
        path = entry.get("ingame_"+key)
        if path:
            parts = Path(path).parts
            if any(p == "break" or p.startswith("break_") for p in parts):
                slot = "break"
            elif "ready" in Path(path).stem:
                slot = "ready"
            result.setdefault(slot, path)
    return [{"caption":CAPTIONS[k], "uri":_b64_uri(v,"image/jpeg")} for k,v in result.items()]


def manifest_entry(folder):
    data = verify_manifest(folder)
    if not data["complete"] or not data.get("slots"):
        raise ValueError("Showcase requires a complete run with recorded captures")
    spec = data["provenance"]["recipe"]
    return dict(id=spec["id"], title=spec["title"], subtitle=spec["callsign"],
                studio_dir=folder/"studio", baked_dir=folder/"baked", glb_name=spec["glb"],
                slots={k:folder/v for k,v in data["slots"].items()})


def _pack_showcase_glb(src_glb: Path, studio_dir: Path, baked_dir: Path, out_glb: Path, *, cold=None) -> str:
    """Embed genuine BC7/BC5-decoded textures from `model.vxm` using lossless WebP (`EXT_texture_webp`)."""
    from aaa_audit import glb_chunks, read_vxm, view_bytes

    doc, old = glb_chunks(src_glb)
    old_images = {img["bufferView"] for img in doc.get("images", []) if "bufferView" in img}
    views, remap, buf = [], {}, bytearray()

    def append(blob: bytes, view: dict) -> int:
        buf.extend(bytes(-len(buf) % 4))
        views.append(dict(view, buffer=0, byteOffset=len(buf), byteLength=len(blob)))
        buf.extend(blob)
        return len(views) - 1

    for idx, view in enumerate(doc["bufferViews"]):
        if idx not in old_images:
            remap[idx] = append(bytes(view_bytes(doc, old, idx)), view)
    for acc in doc["accessors"]:
        if "sparse" in acc:
            raise ValueError("Sparse GLB export unsupported")
        acc["bufferView"] = remap[acc["bufferView"]]

    vxm_path = studio_dir / "model.vxm"
    decoded_maps = None
    tex_origin = "PNG"
    if vxm_path.is_file():
        vx = read_vxm(vxm_path)
        decoded_maps = vx["maps"]
        tex_origin = "BC7/BC5" if vx["version"] == 2 else "QOI"
        if cold is not None and "burned_orm" in decoded_maps:
            Image.fromarray(decoded_maps["burned_orm"]).save(cold, "WEBP", lossless=True, method=4)

    doc["images"], doc["textures"] = [], []
    for i, key in enumerate(MAPS):
        if decoded_maps is not None and key in decoded_maps:
            rgb = np.asarray(decoded_maps[key][..., :3], dtype=np.uint8)
        else:
            with Image.open(baked_dir / f"{key}.png") as im:
                rgb = np.asarray(im.convert("RGB"), dtype=np.uint8)
        webp_io = BytesIO()
        Image.fromarray(rgb, mode="RGB").save(webp_io, format="WEBP", lossless=True, method=4)
        doc["images"].append(dict(name=key, mimeType="image/webp", bufferView=append(webp_io.getvalue(), {})))
        doc["textures"].append(dict(extensions=dict(EXT_texture_webp=dict(source=i))))

    for field in ("extensionsUsed", "extensionsRequired"):
        exts = list(doc.get(field, []))
        if "EXT_texture_webp" not in exts:
            exts.append("EXT_texture_webp")
        doc[field] = exts

    for mat in doc["materials"]:
        mat["pbrMetallicRoughness"] = dict(
            baseColorTexture=dict(index=0),
            metallicRoughnessTexture=dict(index=2),
        )
        mat.update(
            normalTexture=dict(index=1),
            occlusionTexture=dict(index=2),
            emissiveTexture=dict(index=3),
            emissiveFactor=[1.0, 1.0, 1.0],
        )
    doc["bufferViews"] = views
    doc["buffers"] = [dict(byteLength=len(buf))]
    buf.extend(bytes(-len(buf) % 4))
    meta = json.dumps(doc, separators=(",", ":")).encode("utf-8")
    meta += b" " * (-len(meta) % 4)
    header = struct.pack("<4sIII4s", b"glTF", 2, 28 + len(meta) + len(buf), len(meta), b"JSON")
    out_glb.write_bytes(header + meta + struct.pack("<I4s", len(buf), b"BIN\0") + buf)
    return tex_origin


def build_showcase(entries: list[dict], out_html: Path, web_root: Path = Path(".")) -> None:
    from aaa_micro import grain
    from vxm2_to_foundry import visual_stats

    grain_data = base64.b64encode(grain().tobytes()).decode("ascii")
    cards_data = []
    for e in entries:
        studio = Path(e["studio_dir"])
        baked = Path(e["baked_dir"])
        with tempfile.TemporaryDirectory() as tmp:
            glb = Path(tmp) / "asset.glb"
            cold = Path(tmp) / "cold.webp"
            if e.get("phase4"):
                from aaa_audit import read_vxm
                glb = studio/"model.glb"
                raw = (studio/"model.vxm").read_bytes()
                stats = visual_stats(studio, raw)
                decoded = read_vxm(studio/"model.vxm")
                Image.fromarray(decoded["maps"]["burned_orm"]).save(cold, "WEBP", lossless=True, method=3)
                del decoded, raw
                tex_origin = "BC7/BC5 · HFX1" if stats["audit"]["energy_shield_tris"] else "BC7/BC5"
            else:
                stats = json.loads((studio / "stats.json").read_text(encoding="utf-8"))
                tex_origin = _pack_showcase_glb(baked / e["glb_name"], studio, baked, glb, cold=cold)
            cards_data.append(
                dict(
                    id=e["id"],
                    title=markup.escape(e["title"]),
                    subtitle=markup.escape(e.get("subtitle", "")),
                    tex_origin=tex_origin,
                    concept_uri=_b64_uri(e.get("concept"), "image/jpeg"),
                    shots=slots(e),
                    views=e.get("views"),
                    rest_pose=bool(e.get("phase10B")),
                    glb_uri=_b64_uri(glb, "model/gltf-binary"),
                    cold_uri=_b64_uri(cold, "image/webp") if cold.exists() else None,
                    stats=stats,
                )
            )

    generation = "V9" if all((Path(e["baked_dir"])/"story.json").is_file() for e in entries) else "V8"
    phase4 = all(e.get("phase4") for e in entries)
    if phase4:
        generation = next((f"Phase {n}" for n in ("10B","10A",9,8,7,6,4)
                           if any(e.get(f"phase{n}") for e in entries)), "Phase 4")
    coverage = ""
    if generation == "Phase 10B":
        if len(cards_data)!=37 or any(card["stats"]["version"]!=3 for card in cards_data):
            raise ValueError("Expected 37 VXM2 v3 models in the full showcase")
        coverage = "Весь парк в VXM2 v3 · 35 видов техники и сооружений · 37 моделей."
    shots_title = "Ракурсы модели · VXM2" if phase4 else "Игровые кадры · blast.exe · AgX"
    # Keep the large binary strings out of the initial JSON parse. The viewer
    # reads only the selected GLB, and the builder writes them one at a time.
    models = [card.pop("glb_uri") for card in cards_data]
    payload = json.dumps(cards_data, ensure_ascii=False).replace("<", "\\u003c")
    html = f"""<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; connect-src data: blob:">
<title>rts-vox · {generation} · Мастерская техники и сооружений</title>
<style>
  :root {{ color-scheme: dark; --bg: #080c14; --card: #101726; --border: #22304a; --accent: #38bdf8; --text: #e2e8f0; --muted: #94a3b8; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; font-family: system-ui, -apple-system, Segoe UI, sans-serif; background: var(--bg); color: var(--text); padding: 20px 24px; }}
  h1 {{ margin: 0 0 6px; font-size: 22px; letter-spacing: 0.4px; }}
  .lead {{ color: var(--muted); font-size: 13px; margin-bottom: 18px; line-height: 1.5; }}
  .unit-section {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 16px; margin-bottom: 24px; box-shadow: 0 12px 32px rgba(0,0,0,0.35); }}
  .unit-section.active-webgl {{ border-color: #0284c7; }}
  .unit-head {{ display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap; gap: 10px; margin-bottom: 12px; }}
  .unit-title {{ font-size: 18px; font-weight: 700; color: #f8fafc; }}
  .pill-row {{ display: flex; gap: 6px; flex-wrap: wrap; }}
  .pill {{ font-size: 11px; padding: 3px 9px; border-radius: 999px; background: #1a2438; border: 1px solid #2e3f5c; color: #cbd5e1; }}
  .pill.accent {{ border-color: #0284c7; color: #7dd3fc; background: #0c253a; }}
  .grid {{ display: grid; grid-template-columns: 1.25fr 1.05fr 0.95fr; gap: 12px; }}
  @media (max-width: 1280px) {{ .grid {{ grid-template-columns: 1fr; }} }}
  .panel {{ background: #090d15; border: 1px solid #1e293b; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column; }}
  .panel-hdr {{ display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 6px; padding: 7px 10px; font-size: 11px; color: var(--muted); border-bottom: 1px solid #1e293b; background: #0e1524; }}
  .viewport {{ width: 100%; height: 460px; position: relative; cursor: grab; background: #0a101b; overflow: hidden; }}
  .viewport:active {{ cursor: grabbing; }}
  .viewport canvas {{ display: block; width: 100%; height: 100%; }}
  .vp-poster {{ position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; background: #080d17; cursor: pointer; }}
  .vp-poster img {{ width: 100%; height: 100%; object-fit: cover; opacity: 0.86; }}
  .vp-badge {{ position: absolute; bottom: 12px; left: 50%; transform: translateX(-50%); background: rgba(12, 37, 58, 0.92); border: 1px solid #0284c7; color: #bae6fd; padding: 5px 13px; border-radius: 999px; font-size: 11px; pointer-events: none; white-space: nowrap; }}
  .shot-wrap {{ flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; padding: 6px; background: #070a10; position: relative; }}
  .shot-wrap img {{ width: 100%; max-height: 440px; border-radius: 6px; object-fit: contain; cursor: zoom-in; transition: transform 0.15s ease; }}
  .shot-wrap img:hover {{ transform: scale(1.01); }}
  .shot-cap {{ font-size: 10px; color: #94a3b8; margin-top: 4px; }}
  .shots-grid {{ display: grid; grid-template-columns: 1fr 1fr; gap: 8px; padding: 8px; flex: 1; align-content: center; }}
  .shots-grid.single-col {{ grid-template-columns: 1fr; }}
  .shots-grid .shot-wrap img {{ max-height: 205px; }}
  .shots-grid .shot-wrap.wide {{ grid-column: 1 / -1; }}
  .shots-grid .shot-wrap.wide img {{ max-height: 225px; }}
  .ctrl {{ background: #1a2436; color: #e2e8f0; border: 1px solid #334155; border-radius: 6px; padding: 3px 8px; font-size: 11px; cursor: pointer; }}
  .ctrl[aria-pressed=true], select.ctrl {{ border-color: #0284c7; color: #bae6fd; background: #0c253a; }}
  button.ctrl:hover {{ border-color: var(--accent); color: #fff; }}
  #lightbox {{ position: fixed; inset: 0; background: rgba(4, 7, 13, 0.92); display: none; align-items: center; justify-content: center; z-index: 9999; padding: 24px; cursor: zoom-out; }}
  #lightbox img {{ max-width: 96vw; max-height: 94vh; border-radius: 10px; border: 1px solid #334155; box-shadow: 0 20px 60px rgba(0,0,0,0.8); }}
  #fleet-nav:not([hidden]) {{ display:flex; flex-wrap:wrap; gap:8px; align-items:center; margin-bottom:18px }}
  #fleet-nav .ctrl {{ padding:7px 12px }}
  #root.fleet {{ display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:18px }}
  .fleet .unit-section {{ margin:0; min-width:0 }}
  .fleet .grid {{ grid-template-columns:repeat(2,minmax(0,1fr)) }}
  .fleet .panel:first-child, .fleet .panel:nth-child(2):last-child {{ grid-column:1/-1 }}
  .fleet .vp-poster img {{ object-fit:contain }}
  .fleet .viewport {{ height:clamp(320px,29vw,600px) }}
  .fleet .shot-wrap img {{ max-height:190px }}
  .fleet .unit-head {{ min-height:110px; gap:8px }}
  .fleet .panel:first-child .panel-hdr {{ min-height:136px }}
  .fleet .vp-badge {{ white-space:normal; text-align:center; width:max-content; max-width:90% }}
  @media(min-width:861px) and (max-width:1180px) {{
    .fleet .unit-head {{ min-height:140px }}
    .fleet .panel:first-child .panel-hdr {{ min-height:186px }}
    .fleet .viewport {{ height:290px }}
    .fleet .grid {{ display:flex; flex-direction:column }}
  }}
  @media(max-width:860px) {{ #root.fleet {{ grid-template-columns:minmax(0,1fr) }} }}
  @media(max-width:650px) {{ .fleet .grid {{ display:flex; flex-direction:column }} body {{padding:10px}} }}
</style>
</head>
<body>
<h1>rts-vox · {generation} · Мастерская техники и сооружений · {len(entries)}</h1>
<div class="lead">
  {coverage}
  Материалы <b>BC7 / BC5</b> из опубликованных пакетов <code>model.vxm</code>. Один активный контекст WebGL.
  Нажмите на 3D-панель для осмотра модели или на снимок для увеличения.
</div>
<nav id="fleet-nav" hidden></nav>
<div id="root" class="{'fleet' if generation in ('Phase 6','Phase 7','Phase 8','Phase 9','Phase 10A','Phase 10B') else ''}"></div>
<div id="lightbox"><img id="lightbox-img" src="" alt="Zoomed view"></div>

<!-- embedded models -->
<script id="unit-data" type="application/json">{payload}</script>
<script type="module">
import * as THREE from 'three';
import {{ OrbitControls }} from 'three/addons/controls/OrbitControls.js';
import {{ GLTFLoader }} from 'three/addons/loaders/GLTFLoader.js';
import {{ EffectComposer }} from 'three/addons/postprocessing/EffectComposer.js';
import {{ RenderPass }} from 'three/addons/postprocessing/RenderPass.js';
import {{ UnrealBloomPass }} from 'three/addons/postprocessing/UnrealBloomPass.js';
import {{ OutputPass }} from 'three/addons/postprocessing/OutputPass.js';

const DATA = JSON.parse(document.getElementById('unit-data').textContent);
DATA.forEach((card, index) => Object.defineProperty(card,'glb_uri',{{
  get: () => document.getElementById('glb-'+index).textContent
}}));
const root = document.getElementById('root');
const lightbox = document.getElementById('lightbox');
const lightboxImg = document.getElementById('lightbox-img');
lightbox.addEventListener('click', () => {{ lightbox.style.display = 'none'; }});
window.addEventListener('keydown', (e) => {{ if (e.key === 'Escape') lightbox.style.display = 'none'; }});

const loader = new GLTFLoader();
const grainPixels = Uint8Array.from(atob('{grain_data}'), c => c.charCodeAt(0));
function armorShader(shader, grain, strength, metres, cavityEnabled) {{
  shader.uniforms.cavityEnabled = cavityEnabled;
  shader.uniforms.armorGrain = {{value: grain}};
  shader.uniforms.armorStrength = strength;
  shader.uniforms.armorMetres = {{value: metres}};
  function once(src, hook, replacement) {{
    if (src.split(hook).length !== 2) throw new Error('Armor shader hook mismatch: ' + hook);
    return src.replace(hook, replacement);
  }}
  shader.fragmentShader = `uniform sampler2D armorGrain;
uniform float armorStrength;
uniform float armorMetres;
uniform float cavityEnabled;
` + once(shader.fragmentShader, '#include <emissivemap_fragment>', `
#include <emissivemap_fragment>
float armorR = roughnessFactor;
float armorPeak = max(totalEmissiveRadiance.r, max(totalEmissiveRadiance.g, totalEmissiveRadiance.b));
float coat = 1.0 - smoothstep(0.05, 0.35, armorPeak);
float opaque = max(smoothstep(0.13, 0.17, armorR), smoothstep(0.15, 0.55, metalnessFactor));
float shell = coat * cavityEnabled * opaque;
#ifdef USE_NORMALMAP_TANGENTSPACE
  vec2 coord = vNormalMapUv * 100.0;
  vec2 dx9 = dFdx(coord), dy9 = dFdy(coord);
  float grad9 = max(length(dx9), length(dy9));
  float metres9 = max(max(length(dFdx(vViewPosition)), length(dFdy(vViewPosition))) * (10.0 * armorMetres), 1e-4);
  float fade = armorStrength * (1.0 - smoothstep(0.65, 3.5, grad9 * 512.0))
             * smoothstep(0.14, 0.42, armorR) * coat * smoothstep(0.12, 0.55, grad9 / metres9);
  if (fade > 0.001) {{
    vec4 g = textureGrad(armorGrain, coord, dx9, dy9);
    vec2 xy = (g.rg * 2.0 - 1.0) * fade * mix(0.20, 0.68, smoothstep(0.20, 0.65, armorR));
    vec3 baseN = vec3(mapN.xy, max(mapN.z, 0.05));
    vec3 r = baseN / max(length(baseN), 1e-5) + vec3(0., 0., 1.);
    vec3 u = vec3(-xy, sqrt(max(0., 1. - dot(xy, xy))));
    vec3 detailN = tbn * (r * (dot(r, u) / max(r.z, 0.05)) - u);
    normal = length(detailN) > 1e-5 ? detailN / max(length(detailN), 1e-5) : normal;
    float gain9 = mix(0.08, 0.18, smoothstep(0.24, 0.55, armorR));
    roughnessFactor = clamp(armorR + (g.b - 0.5) * gain9 * fade, armorR >= .78 ? .78 : .105, 1.);
    diffuseColor.rgb *= 1.0 + (g.a - 0.5) * 0.035 * fade;
  }}
#endif
`);
  const ao = once(THREE.ShaderChunk.aomap_fragment,
    'reflectedLight.indirectSpecular *= computeSpecularOcclusion( dotNV, ambientOcclusion, material.roughness );',
    `float cavity = 1.0 - clamp(ambientOcclusion, 0.0, 1.0);
     reflectedLight.indirectSpecular *= 1.0 - shell * cavity * (0.40 + 0.40 * cavity);`);
  shader.fragmentShader = once(shader.fragmentShader, '#include <aomap_fragment>', ao);
}}

const link = new URLSearchParams(location.hash.slice(1) || location.search);
const modes = ['Final','Albedo','Normal','AO','Roughness','Metallic','Emission'];
const macroViews = new Map([
  ['eclipse_t1', [-10.16, 1.29439,2.45412,.63994, .596,1.79,.29656]],
  ['aegis_vortex_t1', [0, -.244,2.804,.687, -.574,2.066,.385]],
  ['behemoth', [0, -2.936,3.737,-.882, -2.660,2.969,-.560]],
  ['nimbus', [0, -2.70,3.60,.665, -2.36,2.895,.332]]
]);

// Single shared WebGL2 Renderer + HDR EffectComposer + Sky/Strip PMREM (1 context total!)
const canvas = document.createElement('canvas');
const context = canvas.getContext('webgl2', {{antialias:true, powerPreference:'high-performance', preserveDrawingBuffer:true}});
function setupComparison(cards) {{
  if (!root.classList.contains('fleet')) return;
  const nav = document.getElementById('fleet-nav');
  nav.hidden = false;
  const selectors = ['Слева','Справа'].map((label,i) => {{
    const el = document.createElement('select');
    el.className = 'ctrl';
    el.setAttribute('aria-label',label);
    for (const item of DATA) el.add(new Option(item.title,item.id));
    el.selectedIndex = i;
    nav.append(label,el);
    return el;
  }});
  const compare = document.createElement('button');
  compare.className = 'ctrl';
  compare.textContent = 'Сравнить';
  compare.onclick = () => selectors[0].onchange();
  nav.appendChild(compare);
  const all = document.createElement('button');
  all.className = 'ctrl';
  all.textContent = 'Показать все';
  all.onclick = () => {{
    for (const card of cards.values()) {{ card.sec.hidden = false; card.sec.style.order = ''; }}
  }};
  nav.appendChild(all);
  selectors.forEach((select,index) => select.onchange = () => {{
    const other = selectors[1-index];
    if (other.value === select.value) other.selectedIndex = (select.selectedIndex+1)%DATA.length;
    const selected = selectors.map(el => el.value);
    for (const card of cards.values()) {{
      card.sec.hidden = !selected.includes(card.id);
      card.sec.style.order = String(selected.indexOf(card.id));
    }}
    cards.get(select.value).activate();
    selectors[index].focus({{preventScroll:true}});
  }});
}}
if (!context) {{
  const posters = new Map();
  document.querySelector('.lead').textContent = 'Для вращения модели нужен WebGL 2. Доступны ракурсы спереди и сзади.';
  for (const item of DATA) {{
    const sec = document.createElement('section');
    sec.className = 'unit-section';
    sec.innerHTML = '<h2>' + item.title + '</h2>';
    for (const shot of item.shots) {{
      const img = new Image();
      img.src = shot.uri;
      img.alt = shot.caption;
      img.style.width = '100%';
      sec.appendChild(img);
    }}
    root.appendChild(sec);
    posters.set(item.id,{{id:item.id,sec,activate() {{}}}});
  }}
  setupComparison(posters);
}} else {{
const renderer = new THREE.WebGLRenderer({{canvas,context}});
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2.5));
renderer.shadowMap.enabled = true;
renderer.shadowMap.type = THREE.PCFSoftShadowMap;
renderer.toneMapping = THREE.AgXToneMapping || THREE.ACESFilmicToneMapping;
renderer.toneMappingExposure = 1.02;

function buildOutdoorSkyEnv() {{
  const skyScene = new THREE.Scene();
  const domeGeo = new THREE.SphereGeometry(40, 32, 20);
  const domeMat = new THREE.ShaderMaterial({{
    side: THREE.BackSide,
    depthWrite: false,
    vertexShader: `varying vec3 vDir; void main() {{ vDir = normalize(position); gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }}`,
    fragmentShader: `varying vec3 vDir;
      void main() {{
        float y = vDir.y;
        vec3 zenith = vec3(0.16, 0.31, 0.62);
        vec3 horizon = vec3(0.62, 0.74, 0.88);
        vec3 ground = vec3(0.08, 0.075, 0.068);
        vec3 sky = mix(horizon, zenith, pow(clamp(y, 0.0, 1.0), 0.55));
        vec3 col = y >= 0.0 ? sky : mix(horizon * 0.45, ground, clamp(-y * 3.0, 0.0, 1.0));
        vec3 sunDir = normalize(vec3(14.0, 18.0, 12.0));
        float sunLobe = pow(max(dot(vDir, sunDir), 0.0), 48.0);
        col += vec3(1.4, 1.32, 1.18) * sunLobe;
        gl_FragColor = vec4(col, 1.0);
      }}`
  }});
  const dome = new THREE.Mesh(domeGeo, domeMat);
  skyScene.add(dome);
  const pmrem = new THREE.PMREMGenerator(renderer);
  const rt = pmrem.fromScene(skyScene, 0.02);
  pmrem.dispose();
  domeGeo.dispose();
  domeMat.dispose();
  return rt;
}}

const skyEnv = buildOutdoorSkyEnv();
let stripEnv = null;
function ensureStripEnv() {{
  if (stripEnv) return stripEnv;
  const rig = new THREE.Scene();
  rig.background = new THREE.Color().setRGB(.12, .12, .12);
  for (const [x, w, power] of [[-2, 1.1, 26], [1.7, 4, 0]]) {{
    const card = new THREE.Mesh(
      new THREE.PlaneGeometry(w, 16),
      new THREE.MeshBasicMaterial({{ side: THREE.DoubleSide, color: new THREE.Color().setRGB(power, power, power) }})
    );
    card.position.set(x, 5, 0);
    card.rotation.x = Math.PI / 2;
    rig.add(card);
  }}
  const gen = new THREE.PMREMGenerator(renderer);
  stripEnv = gen.fromScene(rig, 0);
  gen.dispose();
  rig.children.forEach(o => {{ o.geometry.dispose(); o.material.dispose(); }});
  return stripEnv;
}}

const sharedGrain = new THREE.DataTexture(grainPixels, 512, 512, THREE.RGBAFormat);
sharedGrain.wrapS = sharedGrain.wrapT = THREE.RepeatWrapping;
sharedGrain.minFilter = THREE.LinearMipmapLinearFilter;
sharedGrain.magFilter = THREE.LinearFilter;
sharedGrain.generateMipmaps = true;
sharedGrain.anisotropy = renderer.capabilities.getMaxAnisotropy();
sharedGrain.needsUpdate = true;

const sharedRaw = new THREE.ShaderMaterial({{
  toneMapped: false,
  uniforms: {{ atlas: {{ value: null }}, mode: {{ value: 0 }} }},
  vertexShader: `varying vec2 coord;
    void main() {{ coord = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }}`,
  fragmentShader: `uniform sampler2D atlas; uniform int mode; varying vec2 coord;
    void main() {{
      vec3 p = texture2D(atlas, coord).rgb;
      if (mode == 3) p = p.rrr;
      if (mode == 4) p = p.ggg;
      if (mode == 5) p = p.bbb;
      gl_FragColor = vec4(p, 1.);
      if (mode == 1 || mode == 6) {{
        #include <colorspace_fragment>
      }}
    }}`
}});

const initW = 640, initH = 460;
const rtTarget = new THREE.WebGLRenderTarget(initW, initH, {{
  type: THREE.HalfFloatType,
  samples: Math.min(4, renderer.capabilities.maxSamples)
}});
const composer = new EffectComposer(renderer, rtTarget);
composer.setPixelRatio(renderer.getPixelRatio());
const dummyScene = new THREE.Scene();
const dummyCam = new THREE.PerspectiveCamera(20, initW / initH, 0.1, 250);
const renderPass = new RenderPass(dummyScene, dummyCam);
composer.addPass(renderPass);
const bloomPass = new UnrealBloomPass(new THREE.Vector2(initW, initH), 0.105, 0.12, 1.45);
composer.addPass(bloomPass);
composer.addPass(new OutputPass());

const KEY_OFFSET = new THREE.Vector3(14, 18, 12);
let activeCard = null;
let animFrame = 0;
let lastNow = performance.now();
const cards = new Map();

function burned(texture) {{
  const image = texture.image;
  const side = Math.min(2048, image.width || 2048);
  const canvas = document.createElement('canvas');
  canvas.width = side;
  canvas.height = side;
  const ctx = canvas.getContext('2d');
  ctx.drawImage(image, 0, 0, side, side);
  const pixels = ctx.getImageData(0, 0, side, side);
  const d = pixels.data;
  for (let i = 0; i < d.length; i += 4) {{
    d[i + 1] = Math.max(200, d[i + 1]);
    d[i + 2] >>= 1;
  }}
  ctx.putImageData(pixels, 0, 0);
  const result = new THREE.CanvasTexture(canvas);
  result.flipY = false;
  result.anisotropy = renderer.capabilities.getMaxAnisotropy();
  result.needsUpdate = true;
  return result;
}}

for (const item of DATA) {{
  const sec = document.createElement('section');
  sec.className = 'unit-section';
  const st = item.stats || {{}};
  const vxmMb = st.vxm_bytes ? (st.vxm_bytes / 1048576).toFixed(2) + ' MiB' : '—';
  const shotsHtml = '<div class="shots-grid">' + item.shots.map(s =>
    `<div class="shot-wrap"><img class="zoomable" src="${{s.uri}}" alt="${{s.caption}}"><div class="shot-cap">${{s.caption}}</div></div>`
  ).join('') + '</div>';
  const fallbackPoster = item.shots[0]?.uri || item.concept_uri || '';

  sec.innerHTML = `
    <div class="unit-head">
      <div>
        <div class="unit-title">${{item.title}}</div>
        <div style="font-size:12px;color:#94a3b8">${{item.subtitle}}</div>
      </div>
      <div class="pill-row">
        <span class="pill accent">VXM2 v${{st.version || 1}} · ${{item.tex_origin || 'BC7/BC5'}} · AgX</span>
        <span class="pill">Текстуры: ${{st.tex_size || '?'}}px · Em ${{st.map_sizes?.emissive || st.tex_size}}px</span>
        <span class="pill">Вокселей: ${{st.cells || '?'}} @ ${{st.mm || '?'}}мм</span>
        <span class="pill">Треугольники · целая ${{st.intact_tris || '—'}} · срезы ${{st.sliced_tris || '?'}}</span>
        <span class="pill">Pivot err: ${{st.pivot_error_m != null ? st.pivot_error_m.toFixed(4) + 'м' : '—'}}</span>
        <span class="pill">VXM2: ${{vxmMb}}</span>
      </div>
    </div>
    <div class="grid">
      <div class="panel">
        <div class="panel-hdr">
          <span>Дневной свет · WebGL (${{item.tex_origin || 'BC7/BC5'}})</span>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            <select class="ctrl channel" aria-label="Канал текстуры">${{modes.map(m=>`<option>${{m}}</option>`).join('')}}</select>
            <button class="ctrl btn-micro" aria-pressed="true">Micro-Detail: ВКЛ</button>
            ${{macroViews.has(item.id) && st.version>=2 ? '<button class="ctrl btn-macro">Макро · крепёж</button>' : ''}}
            <button class="ctrl btn-bump">Bump ON</button>
            <button class="ctrl btn-strip">Strip-Light Studio</button>
            <button class="ctrl btn-front">3/4 Фронт</button>
            <button class="ctrl btn-rear">3/4 Корма</button>
            <button class="ctrl btn-ortho" aria-pressed="false">Орто</button>
            <select class="ctrl detail-size" aria-label="Размер макро">
              <option value="">Макро · 20°</option>
              ${{[10,20,30].map(cm=>`<option value="${{cm}}">Поле ${{cm}} см</option><option value="-${{cm}}">До брони ${{cm}} см</option>`).join('')}}
            </select>
            <output class="distance"></output>
            <button class="ctrl btn-spin">Башня: вкл</button>
            <button class="ctrl btn-team">Сторона: свои</button>
            <button class="ctrl btn-emission">Питание вкл</button>
            <button class="ctrl btn-cold">Обугливание выкл</button>
            <button class="ctrl btn-neutral">Без окраски</button>
            ${{[0,90,180].map(a=>`<button class="ctrl snap" data-angle="${{a}}">${{a}}°</button>`).join('')}}
            <button class="ctrl btn-bloom">Bloom: вкл</button>
          </div>
        </div>
        <div class="viewport">
          <div class="vp-poster">
            ${{fallbackPoster ? `<img src="${{fallbackPoster}}" alt="${{item.title}}">` : ''}}
            <div class="vp-badge">3D WebGL · Нажмите для интерактивного осмотра</div>
          </div>
        </div>
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>{shots_title}</span></div>
        ${{shotsHtml}}
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>Исходный концепт пользователя</span></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.concept_uri}}" alt="Concept"></div>
      </div>
    </div>
  `;
  if (!item.concept_uri) sec.querySelector('.grid').lastElementChild.remove();
  if (!st.turret_y) sec.querySelectorAll('.btn-spin,.snap').forEach(button => button.hidden = true);
  root.appendChild(sec);

  for (const imgEl of sec.querySelectorAll('img.zoomable')) {{
    imgEl.addEventListener('click', () => {{
      if (imgEl.src) {{
        lightboxImg.src = imgEl.src;
        lightbox.style.display = 'flex';
      }}
    }});
  }}

  const vp = sec.querySelector('.viewport');
  const poster = sec.querySelector('.vp-poster');
  const selected = link.get('model') === item.id;
  const channel = sec.querySelector('.channel');
  if (selected && modes.includes(link.get('mode'))) channel.value = link.get('mode');

  const micro = {{ value: Number(!selected || link.get('micro') !== '0') }};
  let bump = !selected || link.get('bump') !== '0';
  let studio = selected && link.get('strip') === '1';
  let allied = true, powered = true, cold = false, neutral = false;
  let useBloom = true;
  let spinTurret = !item.rest_pose && !studio && !(selected && link.has('yaw'));
  let snap = (!spinTurret && selected) ? THREE.MathUtils.degToRad(Number(link.get('yaw')) || 0) : 0;
  let tSpin = 0, sweep = 0;

  let scene = null, camera = null, controls = null, key = null, hemi = null, rim = null, fill = null, grid = null;
  let turretNode = null, modelRoot = null, coldORM = null, baseORM = null;
  let radius = 4.5, camFront = new THREE.Vector3(14, 7.5, 13), camRear = new THREE.Vector3(-14, 8.0, 12), initTarget = new THREE.Vector3(0, 1.3, 0);
  let savedCamPos = null, savedTarget = null;
  let loading = false, loaded = false, cameraPresetApplied = false;
  const metres = Number(st.scale_m ?? 1);
  const cavityEnabled = {{ value: 1 }};
  const ortho = sec.querySelector('.btn-ortho');
  let parallel = selected && link.get('ortho') === '1';
  const homePosition = () => parallel ? new THREE.Vector3(190,170,-245)
    .setLength(item.views ? Math.max(24,2*radius) : 24).add(initTarget) : camFront;

  function resizeCamera(aspect) {{
    camera.aspect = aspect;
    if (camera.isOrthographicCamera) {{
      if (item.views) {{
        camera.top = 1.04 * radius / Math.min(1, aspect);
        camera.bottom = -camera.top;
      }}
      camera.right = camera.top * aspect;
      camera.left = -camera.right;
    }}
    camera.updateProjectionMatrix();
  }}

  function projection(enabled) {{
    parallel = enabled;
    ortho.setAttribute('aria-pressed',String(enabled));
    const aspect = vp.clientWidth / Math.max(1,vp.clientHeight);
    const half = (item.id.endsWith('_t1') ? 2.45 : 3.60) / metres;
    camera = enabled ? new THREE.OrthographicCamera(-half*aspect,half*aspect,half,-half,.005,250)
                     : new THREE.PerspectiveCamera(20,aspect,.005,250);
    resizeCamera(aspect);
    controls?.dispose();
    controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.07;
    controls.addEventListener('change', updateShadowFrustum);
    controls.addEventListener('end', save);
    renderPass.camera = camera;
    sec.querySelector('.detail-size').value = '';
    sec.querySelector('.distance').textContent = '';
  }}
  const materials = new Set(), textures = new Set();
  const shields = new Set();

  if (selected) {{
    const cam = (link.get('cam') || '').split(',').map(Number);
    if (cam.length === 6 && cam.every(Number.isFinite)) {{
      savedCamPos = new THREE.Vector3(cam[0], cam[1], cam[2]);
      savedTarget = new THREE.Vector3(cam[3], cam[4], cam[5]);
    }}
  }}

  function updateShadowFrustum() {{
    if (!key || !camera || !controls) return;
    const dist = camera.position.distanceTo(controls.target);
    const span = THREE.MathUtils.clamp(dist * 0.24, 0.45, 1.04 * radius);
    Object.assign(key.shadow.camera, {{ left: -span, right: span, bottom: -span, top: span, near: 4, far: 44 }});
    const texel = (2 * span) / key.shadow.mapSize.x;
    key.shadow.normalBias = 1.85 * texel;
    key.shadow.bias = -0.55 * texel / (key.shadow.camera.far - key.shadow.camera.near);
    key.shadow.camera.updateProjectionMatrix();
    key.target.position.copy(controls.target);
    key.position.copy(controls.target).add(KEY_OFFSET);
  }}

  function inspect() {{
    const toggle = sec.querySelector('.btn-micro');
    toggle.textContent = 'Micro-Detail: ' + (micro.value ? 'ВКЛ' : 'ВЫКЛ');
    toggle.setAttribute('aria-pressed', String(!!micro.value));
    sec.querySelector('.btn-bump').textContent = bump ? 'Bump ON' : 'Bump OFF';
    sec.querySelector('.btn-strip').setAttribute('aria-pressed', String(studio));
    if (!scene) return;
    const mode = modes.indexOf(channel.value);
    const mat = materials.values().next().value;
    if (mode && mat) {{
      const activeOrm = (cold && coldORM) ? coldORM : mat.aoMap;
      sharedRaw.uniforms.mode.value = mode;
      sharedRaw.uniforms.atlas.value = [null, mat.map, mat.normalMap, activeOrm, mat.roughnessMap, mat.metalnessMap, mat.emissiveMap][mode];
    }}
    scene.overrideMaterial = mode && mat ? sharedRaw : null;
    for (const mesh of shields) mesh.visible = powered && !cold && !mode;
    if (grid) grid.visible = !mode && !studio;
    const sEnv = studio ? ensureStripEnv() : skyEnv;
    for (const light of [hemi, key, rim, fill]) if (light) light.visible = !studio;
    scene.environment = sEnv.texture;
    scene.environmentIntensity = studio ? 1.0 : 0.62;
    scene.environmentRotation.set(0, 0, 0);
    for (const m of materials) m.normalScale.set(bump ? 1 : 0, bump ? m.userData.normalY : 0);
  }}

  function paint() {{
    cavityEnabled.value = Number(!cold);
    if (cold && !coldORM && baseORM) {{
      coldORM = item.cold_uri ? new THREE.TextureLoader().load(item.cold_uri) : burned(baseORM);
      coldORM.flipY = false;
      coldORM.anisotropy = baseORM.anisotropy;
      textures.add(coldORM);
    }}
    const tint = allied ? [.14, .30, .40] : [.44, .17, .12];
    const rgb = tint.map(value => {{
      const c = value / Math.max(...tint);
      return .20 + .80 * c * (.45 + .55 * c);
    }});
    for (const mat of materials) {{
      if (cold) mat.color.setRGB(0.58, 0.53, 0.49);
      else if (mat.userData.team && !neutral) mat.color.setRGB(...rgb, THREE.SRGBColorSpace);
      else mat.color.setRGB(1, 1, 1);
      mat.emissiveIntensity = powered && !cold && !mat.userData.team ? Number(st.emissive_strength ?? 1) : 0;
      mat.aoMap = mat.roughnessMap = mat.metalnessMap = (cold && coldORM) ? coldORM : baseORM;
      mat.roughness = cold ? 1 : Number(st.roughness_scale ?? 1);
      mat.metalness = Number(st.metallic_scale ?? 1);
    }}
    inspect();
  }}

  function save() {{
    if (!camera || !controls) return;
    const cam = [...camera.position.toArray(), ...controls.target.toArray()].map(x => x.toFixed(5)).join(',');
    const state = new URLSearchParams({{ model: item.id, mode: channel.value, cam, bump: +bump, strip: +studio, micro: micro.value }});
    if (!spinTurret) state.set('yaw', THREE.MathUtils.radToDeg(snap).toFixed(2));
    if (parallel) state.set('ortho','1');
    if (studio && link.has('angle')) state.set('angle',link.get('angle'));
    history.replaceState(null, '', '#' + state);
  }}

  function disposeGpuResources() {{
    if (camera && controls) {{
      savedCamPos = camera.position.clone();
      savedTarget = controls.target.clone();
    }}
    controls?.dispose();
    controls = null;
    if (key) key.shadow.dispose();
    if (grid) {{
      grid.geometry?.dispose();
      [].concat(grid.material).forEach(m => m?.dispose?.());
      grid = null;
    }}
    if (scene) {{
      scene.traverse(obj => obj.geometry?.dispose?.());
    }}
    for (const tex of textures) tex.dispose?.();
    for (const mesh of shields) mesh.material.dispose();
    shields.clear();
    for (const mat of materials) mat.dispose?.();
    textures.clear();
    materials.clear();
    coldORM = null;
    baseORM = null;
    turretNode = null;
    modelRoot = null;
    scene = null;
    camera = null;
    key = hemi = rim = fill = null;
    loaded = false;
    loading = false;
    cameraPresetApplied = false;
  }}

  function mountSceneAndLoad(onReady) {{
    if (loaded) {{ onReady?.(); return; }}
    if (loading) return;
    loading = true;

    scene = new THREE.Scene();
    scene.background = new THREE.Color(0x0b101b);
    scene.environment = skyEnv.texture;
    scene.environmentIntensity = 0.62;

    const w = Math.max(320, vp.clientWidth);
    const h = Math.max(240, vp.clientHeight);
    projection(parallel);

    hemi = new THREE.HemisphereLight(0xbfd9ff, 0x2b2620, 0.48);
    scene.add(hemi);
    key = new THREE.DirectionalLight(0xfff8ef, 2.95);
    key.position.copy(KEY_OFFSET);
    key.castShadow = true;
    key.shadow.mapSize.set(4096, 4096);
    scene.add(key);
    scene.add(key.target);
    rim = new THREE.DirectionalLight(0x72c8ff, 1.05);
    rim.position.set(-16, 10, -13);
    scene.add(rim);
    fill = new THREE.DirectionalLight(0xa4bad4, 0.38);
    fill.position.set(-9, 5, 15);
    scene.add(fill);

    grid = new THREE.GridHelper(16, 16, 0x263854, 0x141e30);
    scene.add(grid);

    if (!item.glb_uri) {{ loading = false; return; }}
    loader.load(item.glb_uri, (gltf) => {{
      if (!scene) return;
      try {{
        modelRoot = gltf.scene;
        modelRoot.traverse((obj) => {{
          const low = (obj.name || '').toLowerCase();
          if (low === 'turret_body' || (!turretNode && low.includes('turret_body'))) {{
            turretNode = obj;
          }}
          if (obj.isMesh) {{
            obj.castShadow = obj.receiveShadow = true;
            const source = obj.material;
            if (/shield_dome/i.test(source.name)) {{
              if (!source.map || !source.emissiveMap) throw new Error('Missing HFX1 lattice');
              obj.castShadow = obj.receiveShadow = false;
              obj.renderOrder = 2;
              const veil = obj.material = source.clone();
              veil.transparent = true;
              veil.depthWrite = false;
              veil.emissiveIntensity = 3.8;
              veil.side = THREE.FrontSide;
              shields.add(obj);
              textures.add(veil.map);
              textures.add(veil.emissiveMap);
              source.dispose();
              return;
            }}
            if (!source.map || !source.normalMap || !source.roughnessMap || !source.aoMap || !source.emissiveMap)
              throw new Error('Missing required PBR texture');
            const mat = obj.material = source.clone();
            mat.userData.team = /team/i.test([source.name, obj.name, obj.parent?.name].join(' '));
            mat.onBeforeCompile = shader => armorShader(shader, sharedGrain, micro, metres, cavityEnabled);
            mat.customProgramCacheKey = () => 'armor-v9';
            mat.aoMapIntensity = 1;
            mat.normalScale.set(1, obj.geometry.attributes.tangent ? 1 : -1);
            mat.userData.normalY = mat.normalScale.y;
            materials.add(mat);
            if (!baseORM) baseORM = mat.roughnessMap;
            for (const tex of [mat.map, mat.normalMap, mat.roughnessMap, mat.aoMap, mat.emissiveMap]) {{
              tex.anisotropy = renderer.capabilities.getMaxAnisotropy();
              tex.needsUpdate = true;
              textures.add(tex);
            }}
            source.dispose();
          }}
        }});
        if (!turretNode) {{
          modelRoot.traverse((obj) => {{
            if (!turretNode && (obj.name || '').toLowerCase().includes('turret')) turretNode = obj;
          }});
        }}
        const box = new THREE.Box3().setFromObject(modelRoot);
        const center = box.getCenter(new THREE.Vector3());
        const size = box.getSize(new THREE.Vector3());
        modelRoot.position.set(-center.x, -box.min.y, -center.z);
        scene.add(modelRoot);

        radius = size.length() * 0.50;
        const dist = radius / Math.sin(THREE.MathUtils.degToRad(10)) * Math.max(.69, 1.01 / camera.aspect);
        initTarget = new THREE.Vector3(0, size.y * 0.44, 0);
        camFront = new THREE.Vector3(dist * 0.68, dist * 0.34, dist * 0.64).add(initTarget);
        camRear = new THREE.Vector3(-dist * 0.66, dist * 0.38, dist * 0.64).add(initTarget);
        if (item.views) {{
          initTarget.y = size.y * .5;
          // Project all eight envelope corners to fit both the tall plants and wide bays.
          const fit = direction => {{
            const eye = new THREE.Vector3(...direction).normalize();
            const right = new THREE.Vector3().crossVectors(camera.up, eye).normalize();
            const up = new THREE.Vector3().crossVectors(eye, right);
            const slope = Math.tan(THREE.MathUtils.degToRad(10));
            let range = 0;
            for (let i=0; i<8; ++i) {{
              const p = new THREE.Vector3(i&1 ? .5 : -.5, i&2 ? .5 : -.5, i&4 ? .5 : -.5).multiply(size);
              range = Math.max(range, p.dot(eye) + Math.max(Math.abs(p.dot(up)),
                               Math.abs(p.dot(right))/camera.aspect)/slope);
            }}
            return eye.multiplyScalar(range * 1.05).add(initTarget);
          }};
          [camFront,camRear] = item.views.map(fit);
          resizeCamera(camera.aspect);
        }}
        if (!cameraPresetApplied) {{
          if (savedCamPos && savedTarget) {{
            camera.position.copy(savedCamPos);
            controls.target.copy(savedTarget);
          }} else {{
            camera.position.copy(homePosition());
            controls.target.copy(initTarget);
          }}
        }}
        if (turretNode && !spinTurret) {{
          turretNode.rotation.y = snap;
          sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
        }}
        controls.update();
        updateShadowFrustum();
        paint();
        loaded = true;
        loading = false;
        if (activeCard === cardApi) {{
          renderPass.scene = scene;
          renderPass.camera = camera;
        }}
        onReady?.();
      }} catch (err) {{
        console.error(item.id, err);
        loading = false;
      }}
    }}, undefined, (err) => {{
      console.error(item.id, err);
      loading = false;
    }});
  }}

  const cardApi = {{
    id: item.id,
    sec,
    vp,
    poster,
    activate(afterLoad) {{
      if (activeCard === cardApi && loaded) {{
        afterLoad?.();
        return;
      }}
      if (activeCard && activeCard !== cardApi) {{
        activeCard.park();
      }}
      activeCard = cardApi;
      sec.classList.add('active-webgl');
      poster.style.display = 'none';
      const w = Math.max(320, vp.clientWidth);
      const h = Math.max(240, vp.clientHeight);
      renderer.setSize(w, h);
      composer.setSize(w, h);
      bloomPass.enabled = useBloom && !studio;
      if (renderer.domElement.parentElement !== vp) {{
        vp.appendChild(renderer.domElement);
      }}
      mountSceneAndLoad(() => {{
        if (activeCard !== cardApi || !scene || !camera) return;
        resizeCamera(w / h);
        renderPass.scene = scene;
        renderPass.camera = camera;
        updateShadowFrustum();
        afterLoad?.();
      }});
    }},
    park() {{
      sec.classList.remove('active-webgl');
      if (loaded && renderer.domElement.parentElement === vp) {{
        try {{
          let img = poster.querySelector('img');
          if (!img) {{
            img = document.createElement('img');
            poster.prepend(img);
          }}
          img.src = renderer.domElement.toDataURL('image/jpeg', 0.88);
        }} catch (_) {{}}
      }}
      poster.style.display = 'flex';
      disposeGpuResources();
    }},
    step(now, dt) {{
      if (!loaded || !scene || !camera || !controls) return;
      if (spinTurret) tSpin += dt * .00072;
      if (studio && !scene.overrideMaterial) {{
        sweep += dt * .0011;
        scene.environmentRotation.z = link.has('angle') ? THREE.MathUtils.degToRad(Number(link.get('angle'))) : 1.24 * Math.sin(sweep);
      }}
      if (turretNode && spinTurret) turretNode.rotation.y = Math.sin(tSpin) * 0.45;
      controls.update();
      if (scene.overrideMaterial) renderer.render(scene, camera);
      else composer.render();
    }},
    resize() {{
      if (activeCard !== cardApi || !camera || vp.clientWidth <= 0 || vp.clientHeight <= 0) return;
      resizeCamera(vp.clientWidth / vp.clientHeight);
      renderer.setSize(vp.clientWidth, vp.clientHeight);
      composer.setSize(vp.clientWidth, vp.clientHeight);
    }},
    save
  }};
  cards.set(item.id, cardApi);

  poster.addEventListener('click', () => cardApi.activate());
  vp.addEventListener('pointerdown', () => {{ if (activeCard !== cardApi) cardApi.activate(); }});

  for (const [keyName, toggle] of Object.entries({{
    team: () => (allied = !allied) ? 'Сторона: свои' : 'Сторона: враги',
    emission: () => (powered = !powered) ? 'Питание вкл' : 'Питание выкл',
    cold: () => (cold = !cold) ? 'Остывший остов' : 'Обугливание выкл',
    neutral: () => (neutral = !neutral) ? 'Вернуть окраску' : 'Без окраски'
  }})) {{
    sec.querySelector('.btn-' + keyName).onclick = ev => {{
      ev.target.textContent = toggle();
      cardApi.activate(() => {{ paint(); save(); }});
    }};
  }}

  channel.onchange = () => cardApi.activate(() => {{ inspect(); save(); }});
  sec.querySelector('.btn-micro').onclick = () => {{
    micro.value = 1 - micro.value;
    cardApi.activate(() => {{ inspect(); save(); }});
  }};
  sec.querySelector('.btn-bump').onclick = () => {{
    bump = !bump;
    cardApi.activate(() => {{ inspect(); save(); }});
  }};
  sec.querySelector('.btn-strip').onclick = () => {{
    studio = !studio;
    bloomPass.enabled = useBloom && !studio;
    if (studio) {{
      channel.value = 'Final';
      spinTurret = false;
      snap = turretNode?.rotation.y || snap;
      sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
    }}
    cardApi.activate(() => {{ inspect(); save(); }});
  }};
  for (const button of sec.querySelectorAll('.snap')) button.onclick = () => {{
    spinTurret = false;
    snap = THREE.MathUtils.degToRad(Number(button.dataset.angle));
    sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
    cardApi.activate(() => {{
      if (turretNode) turretNode.rotation.y = snap;
      save();
    }});
  }};
  ortho.onclick = () => cardApi.activate(() => {{
    projection(!parallel);
    camera.position.copy(homePosition());
    controls.target.copy(initTarget);
    controls.update();
    save();
  }});
  const detail = sec.querySelector('.detail-size');
  detail.onchange = () => cardApi.activate(() => {{
    const cm = Number(detail.value);
    if (!cm) return;
    const ray = new THREE.Raycaster();
    // A view preset can replace the camera before the next animation frame.
    camera.updateMatrixWorld(true);
    modelRoot.updateWorldMatrix(true,true);
    ray.setFromCamera(new THREE.Vector2(0,0),camera);
    const hit = ray.intersectObject(modelRoot,true)[0];
    if (!hit) {{
      detail.value = '';
      sec.querySelector('.distance').textContent = 'Наведите центр на броню';
      return;
    }}
    spinTurret = false;
    snap = turretNode?.rotation.y || 0;
    const dist = cm < 0 ? -cm : cm/(2*Math.tan(Math.PI/18));
    projection(false);
    detail.value = String(cm);
    controls.target.copy(hit.point);
    camera.position.copy(hit.point).addScaledVector(ray.ray.direction,-dist/(100*metres));
    controls.update();
    sec.querySelector('.distance').textContent = dist.toFixed(1)+' см до поверхности';
    sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
    save();
  }});
  sec.querySelector('.btn-macro')?.addEventListener('click', () => {{
    spinTurret = false;
    const view = macroViews.get(item.id);
    snap = THREE.MathUtils.degToRad(view[0]);
    sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
    savedCamPos = new THREE.Vector3().fromArray(view, 1);
    savedTarget = new THREE.Vector3().fromArray(view, 4);
    cardApi.activate(() => {{
      cameraPresetApplied = true;
      if (parallel) projection(false);
      sec.querySelector('.detail-size').value = '';
      sec.querySelector('.distance').textContent = '';
      camera.position.copy(savedCamPos);
      controls.target.copy(savedTarget);
      controls.update();
      updateShadowFrustum();
      if (turretNode) turretNode.rotation.y = snap;
      save();
    }});
  }});
  sec.querySelector('.btn-front').addEventListener('click', () => {{
    cardApi.activate(() => {{
      projection(false);
      camera.position.copy(camFront);
      controls.target.copy(initTarget);
      controls.update();
      updateShadowFrustum();
      save();
    }});
  }});
  sec.querySelector('.btn-rear').addEventListener('click', () => {{
    cardApi.activate(() => {{
      projection(false);
      camera.position.copy(camRear);
      controls.target.copy(initTarget);
      controls.update();
      updateShadowFrustum();
      save();
    }});
  }});
  sec.querySelector('.btn-spin').addEventListener('click', (ev) => {{
    spinTurret = !spinTurret;
    ev.target.textContent = spinTurret ? 'Башня: вкл' : 'Башня: стоп';
    cardApi.activate(() => save());
  }});
  sec.querySelector('.btn-bloom').addEventListener('click', (ev) => {{
    useBloom = !useBloom;
    ev.target.textContent = useBloom ? 'Bloom: вкл' : 'Bloom: выкл';
    cardApi.activate(() => {{ bloomPass.enabled = useBloom && !studio; save(); }});
  }});

  const resizeObs = new ResizeObserver(() => cardApi.resize());
  resizeObs.observe(vp);
  const removal = new MutationObserver(() => {{
    if (sec.isConnected) return;
    removal.disconnect();
    resizeObs.disconnect();
    if (activeCard === cardApi) activeCard = null;
    disposeGpuResources();
    cards.delete(item.id);
    if (!cards.size) {{
      cancelAnimationFrame(animFrame);
      stripEnv?.dispose();
      skyEnv.dispose();
      sharedGrain.dispose();
      sharedRaw.dispose();
      for (const pass of composer.passes) pass.dispose?.();
      composer.dispose();
      rtTarget.dispose();
      renderer.dispose();
    }}
  }});
  removal.observe(root, {{ childList: true }});
}}

function loop(now) {{
  animFrame = requestAnimationFrame(loop);
  const dt = Math.min(100, now - lastNow);
  lastNow = now;
  activeCard?.step(now, dt);
}}
animFrame = requestAnimationFrame(loop);

const visRatios = new Map();
let initialLoading = true;
const scrollObs = new IntersectionObserver((entries) => {{
  for (const ent of entries) {{
    const api = ent.target._cardApi;
    if (api) visRatios.set(api, ent.intersectionRatio);
  }}
  let best = null, bestR = 0.52;
  for (const [api, r] of visRatios) {{
    if (r > bestR) {{ bestR = r; best = api; }}
  }}
  const curR = activeCard ? (visRatios.get(activeCard) ?? 0) : 0;
  if (!initialLoading && best && best !== activeCard && curR < 0.35) {{
    best.activate();
  }}
}}, {{ threshold: [0, 0.25, 0.35, 0.55, 0.8] }});
for (const api of cards.values()) {{
  api.vp._cardApi = api;
  scrollObs.observe(api.vp);
}}

setupComparison(cards);
const initial = cards.get(link.get('model')) || cards.values().next().value;
if (initial) {{
  initial.activate(() => {{
    if (link.get('model') === initial.id) initial.sec.scrollIntoView();
    initialLoading = false;
  }});
}}
}}
</script>
</body>
</html>
"""
    head, script = html.split('<script type="module">', 1)
    source, tail = script.split("</script>", 1)
    html = head + "<script>" + _bundle(source, web_root) + "</script>" + tail
    out_html.parent.mkdir(parents=True, exist_ok=True)
    before,after = html.split("<!-- embedded models -->",1)
    with out_html.open("w",encoding="utf-8",newline="\n") as out:
        out.write(before)
        for i,uri in enumerate(models):
            out.write(f'<script type="application/octet-stream" id="glb-{i}">')
            out.write(uri)
            out.write("</script>\n")
        out.write(after)
    print(f"[OK] Wrote interactive AAA PBR showcase -> {out_html} ({out_html.stat().st_size/1048576:.2f} MB)")


def main() -> None:
    ap = argparse.ArgumentParser()
    source = ap.add_mutually_exclusive_group(required=True)
    source.add_argument("--config", type=Path)
    source.add_argument("--manifest", type=Path)
    source.add_argument("--heroes", type=Path, help="Phase 4 using the V9 concept config and published foundry GLBs")
    ap.add_argument("--fleet", action="store_true", help="Include the fleet waves alongside --heroes")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--web-root", type=Path, default=Path("."),
                    help="Local npm prefix containing three@0.170.0 and esbuild@0.25.12")
    args = ap.parse_args()
    if args.manifest and args.manifest.name != "manifest.json":
        ap.error("Expected a V5 run manifest.json")
    entries = [manifest_entry(args.manifest.parent)] if args.manifest else json.loads(
        (args.heroes or args.config).read_text(encoding="utf-8-sig"))
    if args.fleet and not args.heroes:
        ap.error("--fleet requires --heroes")
    if args.heroes:
        from vxm2_to_foundry import FOUNDRY, MODELS
        from hero_fx_pack import PROOF
        kinds = {v:k for k,v in MODELS.items()}
        for entry in entries:
            kind = kinds[entry["id"]]
            entry.update(phase4=True, studio_dir=str(FOUNDRY/kind), baked_dir=str(FOUNDRY/kind),
                         glb_name="model.glb", slots={"clean":PROOF/f"{kind}-front.preview.jpg",
                                                      "rear":PROOF/f"{kind}-rear.preview.jpg"})
        if args.fleet:
            from aaa_fleet_p6 import UNITS, PROOF as P6
            from aaa_fleet_p7 import UNITS as WAVE2, PROOF as P7
            from aaa_fleet_p8 import UNITS as WAVE3, PROOF as P8, VIEWS
            from aaa_fleet_p9 import UNITS as WAVE4, PROOF as P9, VIEWS as VIEWS9
            from aaa_fleet_p10a import UNITS as WAVE5, PROOF as P10, VIEWS as VIEWS10, stem
            from aaa_fleet_p10b import UNITS as WAVE6, PROOF as P10B, VIEWS as VIEWS10B
            from aaa_fleet_surface import LIBRARY
            frontline = []
            waves = [(WAVE3,P8),(WAVE2,P7),(UNITS,P6)]
            # Keep --fleet usable on a Wave 3 checkout before the first Wave 4 build.
            if all((P9/f"{kind}-damage.preview.jpg").is_file() for kind in WAVE4):
                waves.insert(0,(WAVE4,P9))
            if all((P10/f"{stem(kind)}-damage.preview.jpg").is_file() for kind in WAVE5):
                waves.insert(0,(WAVE5,P10))
            if all((P10B/f"{kind}-damage.preview.jpg").is_file() for kind in WAVE6):
                waves.insert(0,(WAVE6,P10B))
            for wave,proof in waves:
                for kind,(title,call,*_) in wave.items():
                    folder = str(FOUNDRY/kind)
                    shots = {slot:proof/f"{stem(kind)}-{view}.preview.jpg" for slot,view in
                             (("clean","front"),("rear","rear"),("damage_mesh","damage"))}
                    card = dict(id=stem(kind),title=title,subtitle=call,phase4=True,phase6=proof==P6,
                                phase7=proof==P7,studio_dir=folder,baked_dir=folder,
                                glb_name="model.glb",slots=shots)
                    if proof in (P8,P9,P10,P10B):
                        shots["breach"] = shots.pop("damage_mesh")
                        card.update(phase8=proof==P8, phase9=proof==P9, phase10A=proof==P10,
                                    phase10B=proof==P10B,
                                    views={P8:VIEWS,P9:VIEWS9,P10:VIEWS10,P10B:VIEWS10B}[proof][kind][:2])
                    if kind=="EidolonTank":
                        card["concept"] = LIBRARY/".user_uploaded/media_1797687510369_dd91328c.jpg"
                    frontline.append(card)
            entries = frontline+entries
            if any(e.get("phase10B") for e in entries):
                from pack_fleet_vpak import catalog
                folders = [Path(e["studio_dir"]).relative_to(FOUNDRY).as_posix() for e in entries]
                if sorted(folders)!=catalog(FOUNDRY):
                    raise ValueError("Phase 10B showcase must include each fleet entry exactly once")
    build_showcase(entries, args.out, args.web_root)


if __name__ == "__main__":
    main()
