"""Build a standalone interactive HTML PBR Showcase (`AAA-Showcase.html`) for VXM2 units.

Shows:
1. Interactive 3D WebGL PBR viewport (Three.js, telephoto 20° FOV, ACES Filmic,
   embedded Albedo + Normal + ORM + Emissive textures + turret spin toggle)
2. Side-by-side comparison: User Concept Art vs. Live In-Game `blast.exe` RTX Captures
   (Pristine 3/4, Combat Voxel Destruction, and F3 Voxel Grid).
"""
from __future__ import annotations

import argparse
import base64
import json
from pathlib import Path


def _b64_uri(path: Path, mime: str) -> str:
    if not path.exists():
        return ""
    data = base64.b64encode(path.read_bytes()).decode("ascii")
    return f"data:{mime};base64,{data}"


def build_showcase(entries: list[dict], out_html: Path) -> None:
    cards_data = []
    for e in entries:
        stats = {}
        st_path = Path(e["studio_dir"]) / "stats.json"
        if st_path.exists():
            stats = json.loads(st_path.read_text(encoding="utf-8"))
        baked = Path(e["baked_dir"])
        cards_data.append({
            "id": e["id"],
            "title": e["title"],
            "subtitle": e["subtitle"],
            "concept_uri": _b64_uri(Path(e["concept"]), "image/jpeg"),
            "ingame_pristine_uri": _b64_uri(Path(e["ingame_pristine"]), "image/jpeg"),
            "ingame_combat_uri": _b64_uri(Path(e["ingame_combat"]), "image/jpeg"),
            "glb_uri": _b64_uri(baked / e["glb_name"], "model/gltf-binary"),
            "albedo_uri": _b64_uri(baked / "albedo.png", "image/png"),
            "normal_uri": _b64_uri(baked / "normal.png", "image/png"),
            "orm_uri": _b64_uri(baked / "orm.png", "image/png"),
            "emissive_uri": _b64_uri(baked / "emissive.png", "image/png"),
            "stats": stats,
        })

    payload = json.dumps(cards_data)
    html = f"""<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>rts-vox — AAA PBR (VXM2) Showcase</title>
<style>
  :root {{ color-scheme: dark; --bg: #0b0f17; --card: #121826; --border: #243047; --accent: #38bdf8; --text: #e2e8f0; --muted: #94a3b8; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; font-family: system-ui, -apple-system, Segoe UI, sans-serif; background: var(--bg); color: var(--text); padding: 20px; }}
  h1 {{ margin: 0 0 6px; font-size: 22px; letter-spacing: 0.4px; }}
  .lead {{ color: var(--muted); font-size: 13px; margin-bottom: 18px; }}
  .unit-section {{ background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 16px; margin-bottom: 22px; }}
  .unit-head {{ display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap; gap: 10px; margin-bottom: 12px; }}
  .unit-title {{ font-size: 18px; font-weight: 700; color: #f8fafc; }}
  .pill-row {{ display: flex; gap: 6px; flex-wrap: wrap; }}
  .pill {{ font-size: 11px; padding: 3px 8px; border-radius: 999px; background: #1e293b; border: 1px solid #334155; color: #cbd5e1; }}
  .pill.accent {{ border-color: #0284c7; color: #7dd3fc; background: #0c2336; }}
  .grid {{ display: grid; grid-template-columns: 1.25fr 1fr 1fr; gap: 12px; }}
  @media (max-width: 1200px) {{ .grid {{ grid-template-columns: 1fr; }} }}
  .panel {{ background: #090d14; border: 1px solid #1e293b; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column; }}
  .panel-hdr {{ display: flex; justify-content: space-between; align-items: center; padding: 7px 10px; font-size: 11px; color: var(--muted); border-bottom: 1px solid #1e293b; background: #0f1623; }}
  .viewport {{ width: 100%; height: 420px; position: relative; cursor: grab; }}
  .viewport:active {{ cursor: grabbing; }}
  .shot-wrap {{ flex: 1; display: flex; align-items: center; justify-content: center; padding: 6px; background: #070a10; min-height: 200px; }}
  .shot-wrap img {{ max-width: 100%; max-height: 408px; border-radius: 6px; object-fit: contain; }}
  .stack {{ display: grid; grid-template-rows: 1fr 1fr; gap: 10px; }}
  .stack .shot-wrap img {{ max-height: 196px; }}
  button.ctrl {{ background: #1e293b; color: #e2e8f0; border: 1px solid #334155; border-radius: 6px; padding: 3px 8px; font-size: 11px; cursor: pointer; }}
  button.ctrl:hover {{ border-color: var(--accent); color: #fff; }}
</style>
</head>
<body>
<h1>rts-vox — AAA 3D PBR (VXM2) In-Engine Showcase</h1>
<div class="lead">Гибридный пайплайн: Blender 5 (Subsurf/Bevel/Smooth Normals) + Nano Banana 2K PBR текстуры + Cycles RTX OptiX Bake (Albedo/Normal/ORM/Emissive) → VXM2 в живом blast.exe с честными воксельными пробоинами.</div>
<div id="root"></div>

<script type="importmap">
{{
  "imports": {{
    "three": "https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js",
    "three/addons/": "https://cdn.jsdelivr.net/npm/three@0.170.0/examples/jsm/"
  }}
}}
</script>
<script type="module">
import * as THREE from 'three';
import {{ OrbitControls }} from 'three/addons/controls/OrbitControls.js';
import {{ GLTFLoader }} from 'three/addons/loaders/GLTFLoader.js';

const DATA = {payload};
const root = document.getElementById('root');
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
  const vxmMb = st.vxm_bytes ? (st.vxm_bytes / 1048576).toFixed(2) + ' MB' : '—';
  sec.innerHTML = `
    <div class="unit-head">
      <div>
        <div class="unit-title">${{item.title}}</div>
        <div style="font-size:12px;color:#94a3b8">${{item.subtitle}}</div>
      </div>
      <div class="pill-row">
        <span class="pill accent">VXM2 PBR + HDR Bloom</span>
        <span class="pill">Blender 5 OptiX + Nano Banana</span>
        <span class="pill">Текстуры: ${{st.tex_size || '?'}}px (4×QOI)</span>
        <span class="pill">Вокселей: ${{st.cells || '?'}} @ ${{st.mm || '?'}}мм</span>
        <span class="pill">VXM2: ${{vxmMb}}</span>
      </div>
    </div>
    <div class="grid">
      <div class="panel">
        <div class="panel-hdr">
          <span>Интерактивный 3D PBR (Blender + Nano Banana, FOV 20°)</span>
          <div style="display:flex;gap:6px">
            <button class="ctrl btn-spin">Башня: вкл</button>
            <button class="ctrl btn-reset">Сброс камеры</button>
          </div>
        </div>
        <div class="viewport" id="vp-${{item.id}}"></div>
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>Живой рендер в игре (blast.exe RTX 5090 — целый + боевые пробоины)</span></div>
        <div class="stack" style="padding:8px;flex:1">
          <div class="shot-wrap"><img src="${{item.ingame_pristine_uri}}" alt="In-game pristine"></div>
          <div class="shot-wrap"><img src="${{item.ingame_combat_uri}}" alt="In-game combat voxel holes"></div>
        </div>
      </div>
      <div class="panel">
        <div class="panel-hdr"><span>Исходный концепт-лист</span></div>
        <div class="shot-wrap"><img src="${{item.concept_uri}}" alt="Concept"></div>
      </div>
    </div>
  `;
  root.appendChild(sec);

  const vp = sec.querySelector(`#vp-${{item.id}}`);
  const renderer = new THREE.WebGLRenderer({{ antialias: true }});
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  renderer.setSize(vp.clientWidth, vp.clientHeight);
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.25;
  vp.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x0c121e);

  const camera = new THREE.PerspectiveCamera(20, vp.clientWidth / vp.clientHeight, 0.1, 200);
  const controls = new OrbitControls(camera, renderer.domElement);
  controls.enableDamping = true;

  // Studio 3-point PBR lighting
  scene.add(new THREE.HemisphereLight(0xbcd8ff, 0x263244, 1.35));
  const key = new THREE.DirectionalLight(0xfff4e4, 2.8);
  key.position.set(12, 18, 10);
  scene.add(key);
  const rim = new THREE.DirectionalLight(0x52c8ff, 1.45);
  rim.position.set(-14, 9, -12);
  scene.add(rim);
  const fill = new THREE.DirectionalLight(0x94a3b8, 0.75);
  fill.position.set(-8, 4, 14);
  scene.add(fill);

  const grid = new THREE.GridHelper(16, 16, 0x24344d, 0x152033);
  scene.add(grid);

  const mat = new THREE.MeshStandardMaterial({{
    map: loadTex(item.albedo_uri, true),
    normalMap: loadTex(item.normal_uri, false),
    normalScale: new THREE.Vector2(1.0, 1.0),
    aoMap: loadTex(item.orm_uri, false),
    roughnessMap: loadTex(item.orm_uri, false),
    metalnessMap: loadTex(item.orm_uri, false),
    roughness: 1.0,
    metalness: 1.0,
    emissive: new THREE.Color(0xffffff),
    emissiveMap: loadTex(item.emissive_uri, true),
    emissiveIntensity: 3.0,
  }});

  let turretNode = null;
  let spinTurret = true;
  let initCam = new THREE.Vector3(14, 7.5, 13);
  let initTarget = new THREE.Vector3(0, 1.4, 0);

  if (item.glb_uri) {{
    loader.load(item.glb_uri, (gltf) => {{
      const model = gltf.scene;
      model.traverse((obj) => {{
        if (obj.isMesh) {{
          obj.material = mat;
          if (!obj.geometry.attributes.uv2 && obj.geometry.attributes.uv) {{
            obj.geometry.setAttribute('uv2', obj.geometry.attributes.uv);
          }}
          if (obj.name.toLowerCase().includes('turret')) turretNode = obj;
        }}
      }});
      const box = new THREE.Box3().setFromObject(model);
      const center = box.getCenter(new THREE.Vector3());
      const size = box.getSize(new THREE.Vector3());
      model.position.set(-center.x, -box.min.y, -center.z);
      scene.add(model);

      const radius = size.length() * 0.52;
      const dist = radius / Math.sin(THREE.MathUtils.degToRad(10)) * 1.02;
      initTarget = new THREE.Vector3(0, size.y * 0.45, 0);
      initCam = new THREE.Vector3(dist * 0.68, dist * 0.36, dist * 0.64).add(initTarget);
      camera.position.copy(initCam);
      controls.target.copy(initTarget);
      controls.update();
    }});
  }}

  sec.querySelector('.btn-spin').addEventListener('click', (ev) => {{
    spinTurret = !spinTurret;
    ev.target.textContent = spinTurret ? 'Башня: вкл' : 'Башня: стоп';
  }});
  sec.querySelector('.btn-reset').addEventListener('click', () => {{
    camera.position.copy(initCam);
    controls.target.copy(initTarget);
    controls.update();
  }});

  let t = 0;
  function animate() {{
    requestAnimationFrame(animate);
    t += 0.012;
    if (turretNode && spinTurret) turretNode.rotation.y = Math.sin(t) * 0.42;
    controls.update();
    renderer.render(scene, camera);
  }}
  animate();

  new ResizeObserver(() => {{
    if (vp.clientWidth > 0 && vp.clientHeight > 0) {{
      camera.aspect = vp.clientWidth / vp.clientHeight;
      camera.updateProjectionMatrix();
      renderer.setSize(vp.clientWidth, vp.clientHeight);
    }}
  }}).observe(vp);
}}
</script>
</body>
</html>
"""
    out_html.parent.mkdir(parents=True, exist_ok=True)
    out_html.write_text(html, encoding="utf-8")
    print(f"[OK] Wrote interactive AAA PBR showcase -> {out_html} ({out_html.stat().st_size/1048576:.2f} MB)")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    entries = json.loads(args.config.read_text(encoding="utf-8"))
    build_showcase(entries, args.out)


if __name__ == "__main__":
    main()
