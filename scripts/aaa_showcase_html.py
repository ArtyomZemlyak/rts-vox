"""Build a standalone interactive HTML PBR Showcase (`AAA-Showcase.html`) for VXM2 units.

Features:
1. Interactive 3D WebGL PBR viewport (Three.js r170, telephoto 20° FOV, AgX,
   `RoomEnvironment` PMREM Image-Based Lighting for physically accurate metallic reflections,
   `EffectComposer` + `UnrealBloomPass` + `OutputPass` real HDR Bloom, embedded Albedo +
   OpenGL Normal + ORM + Emissive maps, camera presets, and centered bearing turret spin).
2. Side-by-side comparison: User Concept Art vs. Multi-Angle Live In-Game `blast.exe` RTX 5090
   Captures (Pristine 3/4, Rear/Flank 3/4, and Honest Voxel Combat Destruction).
3. Click-to-expand lightbox for inspecting every screenshot & concept sheet in detail.
"""
from __future__ import annotations

import argparse
import base64
import json
import html as markup
import subprocess
import tempfile
import shutil
from aaa_recipe import MAPS, verify_manifest
from pathlib import Path


def _b64_uri(path_str: str | None, mime: str) -> str:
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


def build_showcase(entries: list[dict], out_html: Path, web_root: Path = Path(".")) -> None:
    from aaa_blender_kit import embed_maps
    from aaa_micro import grain
    grain_data = base64.b64encode(grain().tobytes()).decode("ascii")
    cards_data = []
    for e in entries:
        stats = json.loads((Path(e["studio_dir"])/"stats.json").read_text(encoding="utf-8"))
        baked = Path(e["baked_dir"])
        # Normalize legacy stubs and stale embedded images in a private copy.
        # Only the GLB is serialized into the page.
        with tempfile.TemporaryDirectory() as tmp:
            glb = Path(tmp)/"asset.glb"
            shutil.copyfile(baked/e["glb_name"], glb)
            embed_maps(glb, {k:baked/(k+".png") for k in MAPS})
            cards_data.append(dict(id=e["id"], title=markup.escape(e["title"]),
                                   subtitle=markup.escape(e.get("subtitle","")),
                                   concept_uri=_b64_uri(e.get("concept"),"image/jpeg"),
                                   shots=slots(e), glb_uri=_b64_uri(glb,"model/gltf-binary"), stats=stats))

    payload = json.dumps(cards_data, ensure_ascii=False).replace("<", "\\u003c")
    html = f"""<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; connect-src data: blob:">
<title>rts-vox · V8 · Танковая мастерская</title>
<style>
  :root {{ color-scheme: dark; --bg: #080c14; --card: #101726; --border: #22304a; --accent: #38bdf8; --text: #e2e8f0; --muted: #94a3b8; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; font-family: system-ui, -apple-system, Segoe UI, sans-serif; background: var(--bg); color: var(--text); padding: 20px 24px; }}
  h1 {{ margin: 0 0 6px; font-size: 22px; letter-spacing: 0.4px; }}
  .lead {{ color: var(--muted); font-size: 13px; margin-bottom: 18px; line-height: 1.5; }}
  .unit-section {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 16px; margin-bottom: 24px; box-shadow: 0 12px 32px rgba(0,0,0,0.35); }}
  .unit-head {{ display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap; gap: 10px; margin-bottom: 12px; }}
  .unit-title {{ font-size: 18px; font-weight: 700; color: #f8fafc; }}
  .pill-row {{ display: flex; gap: 6px; flex-wrap: wrap; }}
  .pill {{ font-size: 11px; padding: 3px 9px; border-radius: 999px; background: #1a2438; border: 1px solid #2e3f5c; color: #cbd5e1; }}
  .pill.accent {{ border-color: #0284c7; color: #7dd3fc; background: #0c253a; }}
  .grid {{ display: grid; grid-template-columns: 1.25fr 1.05fr 0.95fr; gap: 12px; }}
  @media (max-width: 1280px) {{ .grid {{ grid-template-columns: 1fr; }} }}
  .panel {{ background: #090d15; border: 1px solid #1e293b; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column; }}
  .panel-hdr {{ display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 6px; padding: 7px 10px; font-size: 11px; color: var(--muted); border-bottom: 1px solid #1e293b; background: #0e1524; }}
  .viewport {{ width: 100%; height: 460px; position: relative; cursor: grab; }}
  .viewport:active {{ cursor: grabbing; }}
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
</style>
</head>
<body>
<h1>rts-vox · V8 · Танковая мастерская</h1>
<div class="lead">
  Сравните концепт с игровыми кадрами и студийной моделью. Вращайте камеру мышью, меняйте масштаб колесом.
  В игре освещение зависит от сцены. Нажмите на снимок, чтобы увеличить его.
</div>
<div id="root"></div>
<div id="lightbox"><img id="lightbox-img" src="" alt="Zoomed view"></div>

<script id="unit-data" type="application/json">{payload}</script>
<script type="module">
import * as THREE from 'three';
import {{ OrbitControls }} from 'three/addons/controls/OrbitControls.js';
import {{ GLTFLoader }} from 'three/addons/loaders/GLTFLoader.js';
import {{ RoomEnvironment }} from 'three/addons/environments/RoomEnvironment.js';
import {{ EffectComposer }} from 'three/addons/postprocessing/EffectComposer.js';
import {{ RenderPass }} from 'three/addons/postprocessing/RenderPass.js';
import {{ UnrealBloomPass }} from 'three/addons/postprocessing/UnrealBloomPass.js';
import {{ OutputPass }} from 'three/addons/postprocessing/OutputPass.js';

const DATA = JSON.parse(document.getElementById('unit-data').textContent);
const root = document.getElementById('root');
const lightbox = document.getElementById('lightbox');
const lightboxImg = document.getElementById('lightbox-img');
lightbox.addEventListener('click', () => {{ lightbox.style.display = 'none'; }});
window.addEventListener('keydown', (e) => {{ if (e.key === 'Escape') lightbox.style.display = 'none'; }});

const loader = new GLTFLoader();
const grainPixels = Uint8Array.from(atob('{grain_data}'), c=>c.charCodeAt(0));
function armorShader(shader, grain, strength) {{
  shader.uniforms.armorGrain = {{value:grain}};
  shader.uniforms.armorStrength = strength;
  shader.fragmentShader = `uniform sampler2D armorGrain;
uniform float armorStrength;
` + shader.fragmentShader.replace('#include <normal_fragment_maps>', `
#include <normal_fragment_maps>
#ifdef USE_NORMALMAP_TANGENTSPACE
  vec2 coord = vNormalMapUv * 100.0;
  float footprint = max(length(dFdx(coord)),length(dFdy(coord))) * 512.0;
  float fade = armorStrength * (1.0 - smoothstep(0.65, 3.5, footprint));
  vec4 g = texture2D(armorGrain, coord);
  vec2 xy = (g.rg * 2.0 - 1.0) * fade;
  vec3 r = normalize(mapN) + vec3(0.,0.,1.);
  vec3 u = vec3(-xy, sqrt(max(0.,1.-dot(xy,xy))));
  normal = normalize(tbn * (r * (dot(r,u)/max(r.z,0.0001)) - u));
  roughnessFactor = clamp(roughnessFactor + (g.b - 0.5) * 0.16 * fade, 0., 1.);
  diffuseColor.rgb *= 1.0 + (g.a - 0.5) * 0.08 * fade;
#endif
`);
}}
const link = new URLSearchParams(location.hash.slice(1) || location.search);
const modes = ['Final','Albedo','Normal','AO','Roughness','Metallic','Emission'];
// Centred GLB coordinates, in metres. Keep the approved Eclipse pose.
const macroViews = new Map([
  ['eclipse_t1', [-10.16, 1.29439,2.45412,.63994, .596,1.79,.29656]],
  ['aegis_vortex_t1', [0, -.244,2.804,.687, -.574,2.066,.385]],
  ['behemoth', [0, -2.936,3.737,-.882, -2.660,2.969,-.560]],
  ['nimbus', [0, -2.70,3.60,.665, -2.36,2.895,.332]]
]);


for (const item of DATA) {{
  const sec = document.createElement('section');
  sec.className = 'unit-section';
  const st = item.stats || {{}};
  const vxmMb = st.vxm_bytes ? (st.vxm_bytes / 1048576).toFixed(2) + ' MiB' : '—';
  const shotsHtml = '<div class="shots-grid">' + item.shots.map(s =>
    `<div class="shot-wrap"><img class="zoomable" src="${{s.uri}}" alt="${{s.caption}}"><div class="shot-cap">${{s.caption}}</div></div>`
  ).join('') + '</div>';

  sec.innerHTML = `
    <div class="unit-head">
      <div>
        <div class="unit-title">${{item.title}}</div>
        <div style="font-size:12px;color:#94a3b8">${{item.subtitle}}</div>
      </div>
      <div class="pill-row">
        <span class="pill accent">VXM2 v${{st.version || 1}} · PBR · AgX</span>
        <span class="pill">Текстуры: ${{st.tex_size || '?'}}px · Em ${{st.map_sizes?.emissive || st.tex_size}}px</span>
        <span class="pill">Вокселей: ${{st.cells || '?'}} @ ${{st.mm || '?'}}мм</span>
        <span class="pill">Слайс: ${{st.sliced_tris || '?'}} tris (out_owner=${{st.audit ? st.audit.outside_owner_tris : '?'}})</span>
        <span class="pill">Pivot err: ${{st.pivot_error_m != null ? st.pivot_error_m.toFixed(4) + 'м' : '—'}}</span>
        <span class="pill">VXM2: ${{vxmMb}}</span>
      </div>
    </div>
    <div class="grid">
      <div class="panel">
        <div class="panel-hdr">
          <span>Студийный свет · WebGL · FOV 20°</span>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            <select class="ctrl channel" aria-label="Канал текстуры">${{modes.map(m=>`<option>${{m}}</option>`).join('')}}</select>
            <button class="ctrl btn-micro" aria-pressed="true">Micro-Detail: ВКЛ</button>
            ${{macroViews.has(item.id) && st.version===2 ? '<button class="ctrl btn-macro">Макро · крепёж</button>' : ''}}
            <button class="ctrl btn-bump">Bump ON</button>
            <button class="ctrl btn-strip">Strip-Light Studio</button>
            <button class="ctrl btn-front">3/4 Фронт</button>
            <button class="ctrl btn-rear">3/4 Корма</button>
            <button class="ctrl btn-spin">Башня: вкл</button>
            <button class="ctrl btn-team">Сторона: свои</button>
            <button class="ctrl btn-emission">Питание вкл</button>
            <button class="ctrl btn-cold">Обугливание выкл</button>
            <button class="ctrl btn-neutral">Без окраски</button>
            ${{[0,90,180].map(a=>`<button class="ctrl snap" data-angle="${{a}}">${{a}}°</button>`).join('')}}
            <button class="ctrl btn-bloom">Bloom: вкл</button>
          </div>
        </div>
        <div class="viewport"></div>
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>Игровые кадры · blast.exe · AgX</span></div>
        ${{shotsHtml}}
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>Исходный концепт пользователя</span></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.concept_uri}}" alt="Concept"></div>
      </div>
    </div>
  `;
  if (!item.concept_uri) sec.querySelector('.grid').lastElementChild.remove();
  root.appendChild(sec);

  for (const imgEl of sec.querySelectorAll('img.zoomable')) {{
    imgEl.addEventListener('click', () => {{
      if (imgEl.src) {{
        lightboxImg.src = imgEl.src;
        lightbox.style.display = 'flex';
      }}
    }});
  }}

  const vp = sec.querySelector(".viewport");
  const renderer = new THREE.WebGLRenderer({{ antialias: true, powerPreference: 'high-performance' }});
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 3));
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  renderer.setSize(vp.clientWidth, vp.clientHeight);
  // Match blast.exe AgX tonemapping (`crates/render/src/bin/blast.rs:2341`)
  renderer.toneMapping = THREE.AgXToneMapping || THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.05;
  vp.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x0b101b);

  // Studio PMREM IBL preview environment (clearly distinct from in-game sky/terrain reflections)
  const pmrem = new THREE.PMREMGenerator(renderer);
  const room = new RoomEnvironment();
  const environment = pmrem.fromScene(room, 0.04);
  const envTex = environment.texture;
  room.dispose();
  scene.environment = envTex;
  scene.environmentIntensity = 0.56;
  pmrem.dispose();

  const camera = new THREE.PerspectiveCamera(20, vp.clientWidth / vp.clientHeight, 0.1, 250);
  const controls = new OrbitControls(camera, renderer.domElement);
  controls.enableDamping = true;
  controls.dampingFactor = 0.07;

  // Balanced 3-point key/rim/fill studio lighting matching Diorama sunlight + sky bounce
  const hemi = new THREE.HemisphereLight(0xc2dcff, 0x2c251e, 0.39);
  scene.add(hemi);
  const key = new THREE.DirectionalLight(0xfff3e2, 3.15);
  key.position.set(14, 18, 12);
  key.castShadow = true;
  key.shadow.mapSize.set(4096,4096);
  scene.add(key);
  const rim = new THREE.DirectionalLight(0x5ec8ff, 1.35);
  rim.position.set(-16, 10, -13);
  scene.add(rim);
  const fill = new THREE.DirectionalLight(0x9fb4cc, 0.36);
  fill.position.set(-9, 5, 15);
  scene.add(fill);

  const grid = new THREE.GridHelper(16, 16, 0x263854, 0x141e30);
  scene.add(grid);

  // Real HDR post-processing pipeline with UnrealBloomPass tuned for AgX emissive parity
  const target = new THREE.WebGLRenderTarget(vp.clientWidth,vp.clientHeight,{{
    type:THREE.HalfFloatType, samples:Math.min(4,renderer.capabilities.maxSamples)
  }});
  const composer = new EffectComposer(renderer,target);
  composer.setPixelRatio(renderer.getPixelRatio());
  composer.addPass(new RenderPass(scene, camera));
  const bloomPass = new UnrealBloomPass(
    new THREE.Vector2(vp.clientWidth, vp.clientHeight),
    0.105, // strength
    0.12, // radius
    1.45   // HDR threshold
  );
  composer.addPass(bloomPass);
  composer.addPass(new OutputPass());

  const materials = new Set(), textures = new Set();
  const selected = link.get('model') === item.id;
  const channel = sec.querySelector('.channel');
  if (selected && modes.includes(link.get('mode'))) channel.value = link.get('mode');
  const grain = new THREE.DataTexture(grainPixels,512,512,THREE.RGBAFormat);
  grain.wrapS = grain.wrapT = THREE.RepeatWrapping;
  grain.minFilter = THREE.LinearMipmapLinearFilter;
  grain.magFilter = THREE.LinearFilter;
  grain.generateMipmaps = true;
  grain.anisotropy = renderer.capabilities.getMaxAnisotropy();
  grain.needsUpdate = true;
  textures.add(grain);
  const micro = {{value: Number(!selected || link.get('micro') !== '0')}};
  let bump = !selected || link.get('bump') !== '0';
  let studio = selected && link.get('strip') === '1', stripEnv, sweep = 0;
  const raw = new THREE.ShaderMaterial({{
    toneMapped:false,
    uniforms:{{ atlas:{{value:null}}, mode:{{value:0}} }},
    vertexShader:`varying vec2 coord;
      void main(){{ coord=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }}`,
    fragmentShader:`uniform sampler2D atlas; uniform int mode; varying vec2 coord;
      void main(){{
        vec3 p=texture2D(atlas,coord).rgb;
        if(mode==3) p=p.rrr;
        if(mode==4) p=p.ggg;
        if(mode==5) p=p.bbb;
        gl_FragColor=vec4(p,1.);
        // sRGB textures decode in hardware. Data textures already carry display codes.
        if(mode==1 || mode==6){{
          #include <colorspace_fragment>
        }}
      }}`
  }});
  function makeStrip() {{
    const rig = new THREE.Scene();
    rig.background = new THREE.Color().setRGB(.12,.12,.12);
    for (const [x,w,power] of [[-2,1.1,26],[1.7,4,0]]) {{
      const card = new THREE.Mesh(new THREE.PlaneGeometry(w,16),
        new THREE.MeshBasicMaterial({{side:THREE.DoubleSide,color:new THREE.Color().setRGB(power,power,power)}}));
      card.position.set(x,5,0);
      card.rotation.x = Math.PI/2;
      rig.add(card);
    }}
    const gen = new THREE.PMREMGenerator(renderer);
    stripEnv = gen.fromScene(rig,0);
    gen.dispose();
    rig.children.forEach(o=>{{ o.geometry.dispose(); o.material.dispose(); }});
  }}
  function inspect() {{
    const mode = modes.indexOf(channel.value);
    const mat = materials.values().next().value;
    if (mode && mat) {{
      raw.uniforms.mode.value = mode;
      raw.uniforms.atlas.value = [null,mat.map,mat.normalMap,mat.aoMap,mat.aoMap,mat.aoMap,mat.emissiveMap][mode];
    }}
    scene.overrideMaterial = mode && mat ? raw : null;
    grid.visible = !mode && !studio;
    if (studio && !stripEnv) makeStrip();
    for (const light of [hemi,key,rim,fill]) light.visible = !studio;
    scene.environment = studio ? stripEnv.texture : envTex;
    scene.environmentRotation.set(0,0,0);
    for (const m of materials) m.normalScale.set(bump?1:0,bump?m.userData.normalY:0);
    const toggle = sec.querySelector('.btn-micro');
    toggle.textContent = 'Micro-Detail: ' + (micro.value ? 'ВКЛ' : 'ВЫКЛ');
    toggle.setAttribute('aria-pressed',String(!!micro.value));
    sec.querySelector('.btn-bump').textContent = bump?'Bump ON':'Bump OFF';
    sec.querySelector('.btn-strip').setAttribute('aria-pressed',String(studio));
  }}
  let allied = true, powered = true, cold = false, neutral = false, coldORM = null;
  let snap = 0;
  function paint() {{
    const tint = allied ? [.14,.30,.40] : [.44,.17,.12];
    const rgb = tint.map(value => {{
      const c = value / Math.max(...tint);
      return .20 + .80*c*(.45+.55*c);
    }});
    for (const mat of materials) {{
      if (cold) mat.color.setRGB(0.58, 0.53, 0.49);
      else if (mat.userData.team && !neutral) mat.color.setRGB(...rgb, THREE.SRGBColorSpace);
      else mat.color.setRGB(1,1,1);
      mat.emissiveIntensity = powered && !cold && !mat.userData.team ? Number(st.emissive_strength ?? 1) : 0;
      mat.roughnessMap = mat.metalnessMap = cold ? coldORM : mat.aoMap;
      mat.roughness = cold ? 1 : Number(st.roughness_scale ?? 1);
      mat.metalness = Number(st.metallic_scale ?? 1);
    }}
  }}
  for (const [key, toggle] of Object.entries({{
    team: () => (allied = !allied) ? 'Сторона: свои' : 'Сторона: враги',
    emission: () => (powered = !powered) ? 'Питание вкл' : 'Питание выкл',
    cold: () => (cold = !cold) ? 'Остывший остов' : 'Обугливание выкл',
    neutral: () => (neutral = !neutral) ? 'Вернуть окраску' : 'Без окраски'
  }})) sec.querySelector('.btn-'+key).onclick = ev => {{ ev.target.textContent = toggle(); paint(); }};

  function burned(texture) {{
    const image = texture.image, canvas = document.createElement('canvas');
    canvas.width = image.width; canvas.height = image.height;
    const ctx = canvas.getContext('2d');
    ctx.drawImage(image, 0, 0);
    const pixels = ctx.getImageData(0,0,image.width,image.height);
    for(let i=0;i<pixels.data.length;i+=4) {{
      pixels.data[i+1] = Math.max(200,pixels.data[i+1]);
      pixels.data[i+2] >>= 1;
    }}
    ctx.putImageData(pixels,0,0);
    const result = new THREE.CanvasTexture(canvas);
    result.flipY = false;
    textures.add(result);
    return result;
  }}
  function failed(error) {{
    console.error(item.id, error);
    const message = document.createElement('p');
    message.setAttribute('role','alert');
    message.textContent = 'Ошибка загрузки модели или карт · '+error.message;
    vp.replaceChildren(message);
  }}
  let turretNode = null;
  let spinTurret = !studio && !(selected && link.has('yaw'));
  if (!spinTurret && selected) snap = THREE.MathUtils.degToRad(Number(link.get('yaw')) || 0);
  function save() {{
    const cam = [...camera.position.toArray(),...controls.target.toArray()].map(x=>x.toFixed(5)).join(',');
    const state = new URLSearchParams({{model:item.id,mode:channel.value,cam,bump:+bump,strip:+studio,micro:micro.value}});
    if (!spinTurret) state.set('yaw',THREE.MathUtils.radToDeg(snap).toFixed(2));
    history.replaceState(null,'','#'+state);
  }}
  channel.onchange = () => {{ inspect(); save(); }};
  sec.querySelector('.btn-micro').onclick = () => {{ micro.value=1-micro.value; inspect(); }};
  sec.querySelector('.btn-bump').onclick = () => {{ bump=!bump; inspect(); }};
  sec.querySelector('.btn-strip').onclick = () => {{
    studio=!studio;
    if (studio) {{
      channel.value='Final';
      spinTurret=false;
      snap=turretNode?.rotation.y || 0;
      sec.querySelector('.btn-spin').textContent='Башня: стоп';
    }}
    inspect();
  }};
  sec.addEventListener('click', e=>{{ if(e.target.matches('button.ctrl')) save(); }});
  controls.addEventListener('end', save);
  let useBloom = true;
  let camFront = new THREE.Vector3(14, 7.5, 13);
  let camRear = new THREE.Vector3(-14, 8.0, 12);
  let initTarget = new THREE.Vector3(0, 1.3, 0);

  if (item.glb_uri) {{
    loader.load(item.glb_uri, (gltf) => {{
      try {{
      const model = gltf.scene;
      // Pick the parent `turret_body` Group/Object3D (NOT just one child primitive Mesh!) so ALL turret primitives spin together!
      model.traverse((obj) => {{
        const low = (obj.name || '').toLowerCase();
        if (low === 'turret_body' || (!turretNode && low.includes('turret_body'))) {{
          turretNode = obj;
        }}
        if (obj.isMesh) {{
          obj.castShadow = obj.receiveShadow = true;
          const source = obj.material;
          if (!source.map || !source.normalMap || !source.roughnessMap || !source.aoMap || !source.emissiveMap)
            throw new Error('Missing required PBR texture');
          const mat = obj.material = source.clone();
          mat.userData.team = /team/i.test([source.name,obj.name,obj.parent?.name].join(' '));
          mat.onBeforeCompile = shader => armorShader(shader, grain, micro);
          mat.aoMapIntensity = .95;
          mat.normalScale.set(1,obj.geometry.attributes.tangent ? 1 : -1);
          mat.userData.normalY = mat.normalScale.y;
          materials.add(mat);
          for (const tex of [mat.map,mat.normalMap,mat.roughnessMap,mat.aoMap,mat.emissiveMap]) {{
            tex.anisotropy = renderer.capabilities.getMaxAnisotropy();
            tex.needsUpdate = true;
            textures.add(tex);
          }}
          if (!coldORM) coldORM = burned(mat.roughnessMap);
          source.dispose();
        }}
      }});
      if (!turretNode) {{
        model.traverse((obj) => {{
          if (!turretNode && (obj.name || '').toLowerCase().includes('turret')) turretNode = obj;
        }});
      }}
      paint();
      inspect();
      const box = new THREE.Box3().setFromObject(model);
      const center = box.getCenter(new THREE.Vector3());
      const size = box.getSize(new THREE.Vector3());
      model.position.set(-center.x, -box.min.y, -center.z);
      scene.add(model);

      const radius = size.length() * 0.50;
      const span = 1.04*radius;
      Object.assign(key.shadow.camera,{{left:-span,right:span,bottom:-span,top:span,near:12,far:42}});
      // Size the PCF receiver offset in world texels, including the larger T3/T4.
      const texel = 2*span/key.shadow.mapSize.x;
      key.shadow.normalBias = 2.5*texel;
      key.shadow.bias = -0.75*texel/(key.shadow.camera.far-key.shadow.camera.near);
      key.shadow.camera.updateProjectionMatrix();
      key.target.position.y = size.y*.5;
      scene.add(key.target);
      const dist = radius / Math.sin(THREE.MathUtils.degToRad(10)) * Math.max(.69, 1.01 / camera.aspect);
      initTarget = new THREE.Vector3(0, size.y * 0.44, 0);
      camFront = new THREE.Vector3(dist * 0.68, dist * 0.34, dist * 0.64).add(initTarget);
      camRear = new THREE.Vector3(-dist * 0.66, dist * 0.38, dist * 0.64).add(initTarget);
      camera.position.copy(camFront);
      controls.target.copy(initTarget);
      if (turretNode && !spinTurret) {{
        turretNode.rotation.y = snap;
        sec.querySelector('.btn-spin').textContent='Башня: стоп';
      }}
      if (selected) {{
        const cam=(link.get('cam') || '').split(',').map(Number);
        if (cam.length===6 && cam.every(Number.isFinite)) {{
          camera.position.fromArray(cam); controls.target.fromArray(cam,3);
        }}
        sec.scrollIntoView();
      }}
      controls.update();
      }} catch(error) {{ failed(error); }}
    }}, undefined, failed);
  }}
  for (const button of sec.querySelectorAll('.snap')) button.onclick = () => {{
    spinTurret = false;
    snap = THREE.MathUtils.degToRad(Number(button.dataset.angle));
    if (turretNode) turretNode.rotation.y = snap;
    sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
  }};

  sec.querySelector('.btn-macro')?.addEventListener('click', () => {{
    spinTurret = false;
    const view = macroViews.get(item.id);
    snap = THREE.MathUtils.degToRad(view[0]);
    if (turretNode) turretNode.rotation.y = snap;
    sec.querySelector('.btn-spin').textContent = 'Башня: стоп';
    camera.position.fromArray(view,1);
    controls.target.fromArray(view,4);
    controls.update();
  }});
  sec.querySelector('.btn-front').addEventListener('click', () => {{
    camera.position.copy(camFront);
    controls.target.copy(initTarget);
    controls.update();
  }});
  sec.querySelector('.btn-rear').addEventListener('click', () => {{
    camera.position.copy(camRear);
    controls.target.copy(initTarget);
    controls.update();
  }});
  sec.querySelector('.btn-spin').addEventListener('click', (ev) => {{
    spinTurret = !spinTurret;
    ev.target.textContent = spinTurret ? 'Башня: вкл' : 'Башня: стоп';
  }});
  sec.querySelector('.btn-bloom').addEventListener('click', (ev) => {{
    useBloom = !useBloom;
    bloomPass.enabled = useBloom;
    ev.target.textContent = useBloom ? 'Bloom: вкл' : 'Bloom: выкл';
  }});

  let t = 0, last = performance.now(), frame = 0;
  function animate(now = last) {{
    frame = requestAnimationFrame(animate);
    if (spinTurret) t += Math.min(100, now - last) * .00072;
    if (studio && !scene.overrideMaterial) {{
      sweep += Math.min(100,now-last)*.0011;
      scene.environmentRotation.z = 1.24*Math.sin(sweep);
    }}
    last = now;
    if (turretNode && spinTurret) turretNode.rotation.y = Math.sin(t) * 0.45;
    controls.update();
    if (scene.overrideMaterial) renderer.render(scene,camera);
    else composer.render();
  }}
  const observer = new IntersectionObserver(([entry]) => {{
    if (entry.isIntersecting && !frame) {{ last = performance.now(); animate(); }}
    if (!entry.isIntersecting && frame) {{ cancelAnimationFrame(frame); frame = 0; }}
  }});
  observer.observe(vp);
  const resize = new ResizeObserver(() => {{
    if (vp.clientWidth > 0 && vp.clientHeight > 0) {{
      camera.aspect = vp.clientWidth / vp.clientHeight;
      camera.updateProjectionMatrix();
      renderer.setSize(vp.clientWidth, vp.clientHeight);
      composer.setSize(vp.clientWidth, vp.clientHeight);
    }}
  }});
  resize.observe(vp);
  const removal = new MutationObserver(() => {{
    if (sec.isConnected) return;
    cancelAnimationFrame(frame);
    removal.disconnect(); observer.disconnect(); resize.disconnect(); controls.dispose();
    stripEnv?.dispose(); raw.dispose(); key.shadow.dispose();
    for (const object of [...textures,...materials,...composer.passes,composer,environment,renderer]) object.dispose?.();
    scene.traverse(obj => obj.geometry?.dispose());
  }});
  removal.observe(root, {{childList:true}});
}}
</script>
</body>
</html>
"""
    head, script = html.split('<script type="module">', 1)
    source, tail = script.split("</script>", 1)
    html = head + "<script>" + _bundle(source, web_root) + "</script>" + tail
    out_html.parent.mkdir(parents=True, exist_ok=True)
    out_html.write_text(html, encoding="utf-8")
    print(f"[OK] Wrote interactive AAA PBR showcase -> {out_html} ({out_html.stat().st_size/1048576:.2f} MB)")


def main() -> None:
    ap = argparse.ArgumentParser()
    source = ap.add_mutually_exclusive_group(required=True)
    source.add_argument("--config", type=Path)
    source.add_argument("--manifest", type=Path)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--web-root", type=Path, default=Path("."),
                    help="Local npm prefix containing three@0.170.0 and esbuild@0.25.12")
    args = ap.parse_args()
    if args.manifest and args.manifest.name != "manifest.json":
        ap.error("Expected a V5 run manifest.json")
    entries = [manifest_entry(args.manifest.parent)] if args.manifest else json.loads(args.config.read_text(encoding="utf-8-sig"))
    build_showcase(entries, args.out, args.web_root)


if __name__ == "__main__":
    main()
