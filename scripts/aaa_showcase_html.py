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
from pathlib import Path


def _b64_uri(path_str: str | None, mime: str) -> str:
    if not path_str:
        return ""
    path = Path(path_str)
    if not path.exists():
        return ""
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


def build_showcase(entries: list[dict], out_html: Path, web_root: Path = Path(".")) -> None:
    cards_data = []
    for e in entries:
        stats = {}
        st_path = Path(e["studio_dir"]) / "stats.json"
        if st_path.exists():
            stats = json.loads(st_path.read_text(encoding="utf-8"))
        baked = Path(e["baked_dir"])
        cards_data.append({
            "id": e["id"],
            "title": markup.escape(e["title"]),
            "subtitle": markup.escape(e["subtitle"]),
            "concept_uri": _b64_uri(e.get("concept"), "image/jpeg"),
            "ingame_pristine_uri": _b64_uri(e.get("ingame_pristine"), "image/jpeg"),
            "ingame_rear_uri": _b64_uri(e.get("ingame_rear"), "image/jpeg"),
            "ingame_combat_uri": _b64_uri(e.get("ingame_combat"), "image/jpeg"),
            "ingame_f3_uri": _b64_uri(e.get("ingame_f3"), "image/jpeg"),
            "glb_uri": _b64_uri(str(baked / e["glb_name"]), "model/gltf-binary"),
            "albedo_uri": _b64_uri(str(baked / "albedo.png"), "image/png"),
            "normal_uri": _b64_uri(str(baked / "normal.png"), "image/png"),
            "orm_uri": _b64_uri(str(baked / "orm.png"), "image/png"),
            "emissive_uri": _b64_uri(str(baked / "emissive.png"), "image/png"),
            "stats": stats,
        })

    payload = json.dumps(cards_data).replace("<", "\\u003c")
    html = f"""<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; connect-src data: blob:">
<title>rts-vox — AAA PBR (VXM2) In-Engine Showcase</title>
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
  button.ctrl {{ background: #1a2436; color: #e2e8f0; border: 1px solid #334155; border-radius: 6px; padding: 3px 8px; font-size: 11px; cursor: pointer; }}
  button.ctrl:hover {{ border-color: var(--accent); color: #fff; }}
  #lightbox {{ position: fixed; inset: 0; background: rgba(4, 7, 13, 0.92); display: none; align-items: center; justify-content: center; z-index: 9999; padding: 24px; cursor: zoom-out; }}
  #lightbox img {{ max-width: 96vw; max-height: 94vh; border-radius: 10px; border: 1px solid #334155; box-shadow: 0 20px 60px rgba(0,0,0,0.8); }}
</style>
</head>
<body>
<h1>rts-vox — AAA 3D PBR (VXM2) In-Engine Showcase</h1>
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
const texLoader = new THREE.TextureLoader();

function loadTex(uri, isSRGB) {{
  if (!uri) return null;
  const t = texLoader.load(uri);
  t.flipY = false;
  t.colorSpace = isSRGB ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  t.anisotropy = 8;
  return t;
}}

for (const item of DATA) {{
  const sec = document.createElement('section');
  sec.className = 'unit-section';
  const st = item.stats || {{}};
  const vxmMb = st.vxm_bytes ? (st.vxm_bytes / 1048576).toFixed(2) + ' MiB' : '—';
  const hasRear = Boolean(item.ingame_rear_uri);
  const hasF3 = Boolean(item.ingame_f3_uri);

  let shotsHtml = '';
  if (hasRear && hasF3) {{
    shotsHtml = `
      <div class="shots-grid">
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_pristine_uri}}" alt="Pristine front 3/4"><div class="shot-cap">Фронт 3/4 (blast.exe)</div></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_rear_uri}}" alt="Pristine rear 3/4"><div class="shot-cap">Корма / борт 3/4 (blast.exe)</div></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_combat_uri}}" alt="Наведение в бою"><div class="shot-cap">Наведение в бою</div></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_f3_uri}}" alt="Physical voxel fracture"><div class="shot-cap">Остов после взрыва</div></div>
      </div>`;
  }} else if (hasRear) {{
    shotsHtml = `
      <div class="shots-grid">
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_pristine_uri}}" alt="Pristine front 3/4"><div class="shot-cap">Фронт 3/4 (blast.exe)</div></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_rear_uri}}" alt="Pristine rear 3/4"><div class="shot-cap">Корма 3/4 (blast.exe)</div></div>
        <div class="shot-wrap wide"><img class="zoomable" src="${{item.ingame_combat_uri}}" alt="Combat voxel damage"><div class="shot-cap">Наведение в бою</div></div>
      </div>`;
  }} else {{
    shotsHtml = `
      <div class="shots-grid single-col">
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_pristine_uri}}" alt="Pristine 3/4"><div class="shot-cap">Целый в игре (blast.exe)</div></div>
        <div class="shot-wrap"><img class="zoomable" src="${{item.ingame_combat_uri}}" alt="Combat voxel damage"><div class="shot-cap">Наведение в бою</div></div>
      </div>`;
  }}

  sec.innerHTML = `
    <div class="unit-head">
      <div>
        <div class="unit-title">${{item.title}}</div>
        <div style="font-size:12px;color:#94a3b8">${{item.subtitle}}</div>
      </div>
      <div class="pill-row">
        <span class="pill accent">VXM2 V4 PBR + PMREM IBL + AgX Bloom</span>
        <span class="pill">Текстуры: ${{st.tex_size || '?'}}px (4×QOI)</span>
        <span class="pill">Вокселей: ${{st.cells || '?'}} @ ${{st.mm || '?'}}мм</span>
        <span class="pill">Слайс: ${{st.sliced_tris || '?'}} tris (out_owner=${{st.audit ? st.audit.outside_owner_tris : '?'}})</span>
        <span class="pill">Pivot err: ${{st.pivot_error_m !== undefined ? st.pivot_error_m.toFixed(4) + 'м' : '—'}}</span>
        <span class="pill">VXM2: ${{vxmMb}}</span>
      </div>
    </div>
    <div class="grid">
      <div class="panel">
        <div class="panel-hdr">
          <span>Студийный 3D предпросмотр (Three.js r170 PMREM + AgX + Bloom, FOV 20°)</span>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            <button class="ctrl btn-front">3/4 Фронт</button>
            <button class="ctrl btn-rear">3/4 Корма</button>
            <button class="ctrl btn-spin">Башня: вкл</button>
            <button class="ctrl btn-team">Сторона: свои</button>
            <button class="ctrl btn-emission">Свет: вкл</button>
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
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  renderer.setSize(vp.clientWidth, vp.clientHeight);
  // Match blast.exe AgX tonemapping (`crates/render/src/bin/blast.rs:2341`)
  renderer.toneMapping = THREE.AgXToneMapping || THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.05;
  vp.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x0b101b);

  // Studio PMREM IBL preview environment (clearly distinct from in-game sky/terrain reflections)
  const pmrem = new THREE.PMREMGenerator(renderer);
  const envTex = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
  scene.environment = envTex;
  scene.environmentIntensity = 0.73;
  pmrem.dispose();

  const camera = new THREE.PerspectiveCamera(20, vp.clientWidth / vp.clientHeight, 0.1, 250);
  const controls = new OrbitControls(camera, renderer.domElement);
  controls.enableDamping = true;
  controls.dampingFactor = 0.07;

  // Balanced 3-point key/rim/fill studio lighting matching Diorama sunlight + sky bounce
  scene.add(new THREE.HemisphereLight(0xc2dcff, 0x2c251e, 0.85));
  const key = new THREE.DirectionalLight(0xfff3e2, 2.4);
  key.position.set(14, 18, 12);
  scene.add(key);
  const rim = new THREE.DirectionalLight(0x5ec8ff, 1.35);
  rim.position.set(-16, 10, -13);
  scene.add(rim);
  const fill = new THREE.DirectionalLight(0x9fb4cc, 0.65);
  fill.position.set(-9, 5, 15);
  scene.add(fill);

  const grid = new THREE.GridHelper(16, 16, 0x263854, 0x141e30);
  scene.add(grid);

  // Real HDR post-processing pipeline with UnrealBloomPass tuned for AgX emissive parity
  const composer = new EffectComposer(renderer);
  composer.addPass(new RenderPass(scene, camera));
  const bloomPass = new UnrealBloomPass(
    new THREE.Vector2(vp.clientWidth, vp.clientHeight),
    0.145, // strength
    0.25, // radius
    1.2   // HDR threshold
  );
  composer.addPass(bloomPass);
  composer.addPass(new OutputPass());

  const ormTex = loadTex(item.orm_uri, false);
  const emStrength = Number(st.emissive_strength ?? 6.5);
  const roughScale = Number(st.roughness_scale ?? 1.0);
  const metalScale = Number(st.metallic_scale ?? 1.0);
  const baseMatOpts = {{
    map: loadTex(item.albedo_uri, true),
    normalMap: loadTex(item.normal_uri, false),
    aoMap: ormTex,
    aoMapIntensity: 0.95,
    roughnessMap: ormTex,
    metalnessMap: ormTex,
    roughness: roughScale,
    metalness: metalScale,
    emissive: new THREE.Color(0xffffff),
    emissiveMap: loadTex(item.emissive_uri, true),
    emissiveIntensity: item.emissive_uri ? emStrength : 0,
  }};
  // Three.js r170 GLTFLoader uses normalScale (1, +1) when MikkTSpace TANGENT exists, (1, -1) when absent
  const matWithTangent = new THREE.MeshStandardMaterial({{ ...baseMatOpts, normalScale: new THREE.Vector2(1.0, 1.0) }});
  const matNoTangent = new THREE.MeshStandardMaterial({{ ...baseMatOpts, normalScale: new THREE.Vector2(1.0, -1.0) }});

  const teamMats = [matNoTangent.clone(), matWithTangent.clone()];
  let allied = true;
  function paint() {{
    // Same sRGB accents and transfer as witness::tint_of_bucket and draw_pbr.
    const tint = allied ? [.14, .30, .40] : [.44, .17, .12];
    const rgb = tint.map(value => {{
      const c = value / Math.max(...tint);
      return .20 + .80 * c * (.45 + .55 * c);
    }});
    for (const mat of teamMats) mat.color.setRGB(...rgb, THREE.SRGBColorSpace);
  }}
  paint();
  sec.querySelector('.btn-team').addEventListener('click', ev => {{
    allied = !allied;
    paint();
    ev.target.textContent = allied ? 'Сторона: свои' : 'Сторона: враги';
  }});
  let powered = true;
  sec.querySelector('.btn-emission').addEventListener('click', ev => {{
    powered = !powered;
    for (const mat of [...teamMats, matWithTangent, matNoTangent])
      mat.emissiveIntensity = powered ? baseMatOpts.emissiveIntensity : 0;
    ev.target.textContent = powered ? 'Свет: вкл' : 'Свет: выкл';
  }});
  let turretNode = null;
  let spinTurret = true;
  let useBloom = true;
  let camFront = new THREE.Vector3(14, 7.5, 13);
  let camRear = new THREE.Vector3(-14, 8.0, 12);
  let initTarget = new THREE.Vector3(0, 1.3, 0);

  if (item.glb_uri) {{
    loader.load(item.glb_uri, (gltf) => {{
      const model = gltf.scene;
      // Pick the parent `turret_body` Group/Object3D (NOT just one child primitive Mesh!) so ALL turret primitives spin together!
      model.traverse((obj) => {{
        const low = (obj.name || '').toLowerCase();
        if (low === 'turret_body' || (!turretNode && low.includes('turret_body'))) {{
          turretNode = obj;
        }}
        if (obj.isMesh) {{
          const hasTan = Boolean(obj.geometry && obj.geometry.attributes && obj.geometry.attributes.tangent);
          const team = /team/i.test(obj.material.name || '');
          obj.material = team ? teamMats[Number(hasTan)] : (hasTan ? matWithTangent : matNoTangent);
          if (!obj.geometry.attributes.uv2 && obj.geometry.attributes.uv) {{
            obj.geometry.setAttribute('uv2', obj.geometry.attributes.uv);
          }}
        }}
      }});
      if (!turretNode) {{
        model.traverse((obj) => {{
          if (!turretNode && (obj.name || '').toLowerCase().includes('turret')) turretNode = obj;
        }});
      }}
      const box = new THREE.Box3().setFromObject(model);
      const center = box.getCenter(new THREE.Vector3());
      const size = box.getSize(new THREE.Vector3());
      model.position.set(-center.x, -box.min.y, -center.z);
      scene.add(model);

      const radius = size.length() * 0.50;
      const dist = radius / Math.sin(THREE.MathUtils.degToRad(10)) * Math.max(.69, 1.01 / camera.aspect);
      initTarget = new THREE.Vector3(0, size.y * 0.44, 0);
      camFront = new THREE.Vector3(dist * 0.68, dist * 0.34, dist * 0.64).add(initTarget);
      camRear = new THREE.Vector3(-dist * 0.66, dist * 0.38, dist * 0.64).add(initTarget);
      camera.position.copy(camFront);
      controls.target.copy(initTarget);
      controls.update();
    }});
  }}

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

  let t = 0, last = performance.now();
  function animate(now = last) {{
    requestAnimationFrame(animate);
    if (spinTurret) t += Math.min(100, now - last) * .00072;
    last = now;
    if (turretNode && spinTurret) turretNode.rotation.y = Math.sin(t) * 0.45;
    controls.update();
    composer.render();
  }}
  animate();

  new ResizeObserver(() => {{
    if (vp.clientWidth > 0 && vp.clientHeight > 0) {{
      camera.aspect = vp.clientWidth / vp.clientHeight;
      camera.updateProjectionMatrix();
      renderer.setSize(vp.clientWidth, vp.clientHeight);
      composer.setSize(vp.clientWidth, vp.clientHeight);
    }}
  }}).observe(vp);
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
    ap.add_argument("--config", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--web-root", type=Path, default=Path("."),
                    help="Local npm prefix containing three@0.170.0 and esbuild@0.25.12")
    args = ap.parse_args()
    entries = json.loads(args.config.read_text(encoding="utf-8-sig"))
    build_showcase(entries, args.out, args.web_root)


if __name__ == "__main__":
    main()
