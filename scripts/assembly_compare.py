"""Capture aligned old/new unit and building views and build a local Refit.html gallery."""

import argparse
import base64
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from math import hypot
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import fleet_release

CATEGORIES = (
    ("all", "Все"),
    ("vehicles", "Техника"),
    ("mechs", "Шагоходы"),
    ("buildings", "Сооружения"),
)
DIRECT_GLB = frozenset(fleet_release.DRIVES)
MODEL_SPECS = (
    ("Tank", "Танк", "Гусеничная машина", "vehicles"),
    ("LightningTank", "Электротанк", "Гусеничная машина", "vehicles"),
    ("EidolonTank", "Скат", "Двуствольная машина с утопленными гусеницами", "vehicles"),
    ("Artillery", "Артиллерия", "Самоходная артиллерия", "vehicles"),
    ("ArtilleryT2", "Картечная артиллерия", "Самоходная артиллерия Т2", "vehicles"),
    ("Meridian", "Меридиан", "Боевое шасси с проверкой связности деталей", "vehicles"),
    ("Iris", "Ирис", "Боевое шасси с проверкой связности деталей", "vehicles"),
    ("Fumarole", "Фумарола", "Боевое шасси с проверкой связности деталей", "vehicles"),
    ("Strider", "Шагоход", "Шагающая машина", "mechs"),
    ("Spider", "Паук", "Шагающая машина", "mechs"),
    ("Walker04", "Тяжёлый шагоход", "Тяжёлая шагающая машина", "mechs"),
    ("Commander", "Командир", "Командный шагоход", "mechs"),
    ("RazlomT3", "Разлом", "Волновая турель Т3", "vehicles"),
    ("PryahaT4", "Пряха", "Спецмашина Т4", "vehicles"),
    ("KupelT4", "Купель", "Спецмашина Т4", "vehicles"),
    ("Crawler", "Краулер", "Спецмашина", "vehicles"),
    ("SkobaDrone", "Скоба", "Инженерный дрон", "vehicles"),
    ("Base", "Командная база", "Командное сооружение", "buildings"),
    ("TurretT1", "Турель Т1", "Оборонительная турель Т1", "buildings"),
    ("TurretT2", "Энерготурель Т2", "Энергетическая турель Т2", "buildings"),
    ("ArtilleryTurretT2", "Артиллерийская башня", "Дальнобойная башня Т2", "buildings"),
    ("ArtilleryTurretT3", "Осадная башня", "Осадная артиллерийская башня Т3", "buildings"),
    ("NuclearSilo", "Ядерная шахта", "Стратегическая пусковая шахта", "buildings"),
    ("GrebenStorage", "Склад «Гребень»", "Хранилище ресурсов", "buildings"),
    ("KilFactoryT1", "Киль Т1", "Производственный завод Т1", "buildings"),
    ("KilFactoryT2", "Киль Т2", "Производственный завод Т2", "buildings"),
    ("KilFactoryT3", "Киль Т3", "Производственный завод Т3", "buildings"),
    ("KilFactoryT4", "Киль Т4", "Производственный завод Т4", "buildings"),
    ("PowerPlantT1", "Электростанция Т1", "Энергоустановка Т1", "buildings"),
    ("PowerPlantT2", "Электростанция Т2", "Энергоустановка Т2", "buildings"),
    ("PowerPlantT3", "Электростанция Т3", "Энергоустановка Т3", "buildings"),
)
MODELS = tuple((kind, name, role) for kind, name, role, _ in MODEL_SPECS)
MODEL_MAP = {kind: (name, role) for kind, name, role in MODELS}
MODEL_CATEGORY = {kind: category for kind, _, _, category in MODEL_SPECS}
ENV_OVERRIDES = {
    "RTS_VOX_SURFACE": "off",
    "RTS_VOX_GEOMETRY": "off",
    "RTS_VOX_MODEL_ATLAS": "on",
    "RTS_VOX_GRID": "0",
    "RTS_VOX_MODEL": "mesh",
}
WIN_W = 1440
WIN_H = 1000
CROP_X = 140
CROP_Y = 88
CROP_W = 1160
CROP_H = 692
CROP_FILTER = f"crop={CROP_W}:{CROP_H}:{CROP_X}:{CROP_Y}"
CROP_QUALITY = "4"
TARGET_W = 730.0
TARGET_H = 515.0
MAX_SIDE_PX = min(WIN_W / 2.0 - CROP_X, CROP_X + CROP_W - WIN_W / 2.0) - 80.0
MAX_ABOVE_PX = (WIN_H / 2.0 - CROP_Y) - 60.0
MAX_BELOW_PX = (CROP_Y + CROP_H - WIN_H / 2.0) - 36.0
MIN_ZOOM = 0.5
TIMEOUT_SEC = 150
CAMERA_OFFSETS = {
    "PryahaT4": (340.0, 117.0, 112.0),
    "KupelT4": (225.0, 196.0, 210.0),
}
DEFAULT_CAMERA_OFFSET = (-190.0, 170.0, 245.0)


def sha256_file(path):
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def hidden_kwargs():
    if os.name != "nt":
        return {}
    si = subprocess.STARTUPINFO()
    si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    si.wShowWindow = subprocess.SW_HIDE
    return {"startupinfo": si, "creationflags": subprocess.CREATE_NO_WINDOW}


def validate_root(root):
    if root == root.parent or root == ROOT or ROOT in root.parents:
        raise ValueError(f"Unsafe output root: {root}")
    for name in ("crates", "scripts", "data", "docs", ".git"):
        guarded = ROOT / name
        if root == guarded or guarded in root.parents:
            raise ValueError(f"Refusing source tree output root: {root}")


def camera_basis(kind):
    ox, oy, oz = CAMERA_OFFSETS.get(kind, DEFAULT_CAMERA_OFFSET)
    rh = hypot(ox, oz)
    dist = hypot(rh, oy)
    if rh == 0.0 or dist == 0.0:
        raise ValueError(f"{kind}: degenerate camera offset")
    right = (oz / rh, 0.0, -ox / rh)
    up = (-(ox * oy) / (rh * dist), rh / dist, -(oz * oy) / (rh * dist))
    return right, up


def projected_bounds_dm(grid, kind):
    parts = json.loads((grid / f"{kind}.json").read_bytes())
    data = (grid / f"{kind}.bin").read_bytes()
    if not parts:
        raise ValueError(f"{kind}: empty grid json")
    root_mm = parts[0]["mm"]
    unit_top = (parts[0]["size"][1] * root_mm) // 100
    anchor_y = float(max(14, unit_top // 2))
    base_h_dm = float(max(100, unit_top + 30))
    scale_dm = root_mm / 100.0
    (rx, ry, rz), (ux, uy, uz) = camera_basis(kind)
    u_min = v_min = float("inf")
    u_max = v_max = float("-inf")
    pos = 0
    for part in parts:
        nx, ny, nz = part["size"]
        vol = nx * ny * nz
        raw = data[pos : pos + vol]
        if len(raw) != vol:
            raise ValueError(f"{kind}: truncated grid volume")
        pos += vol
        ox, oy, oz = part["origin"]
        ax, ay, az = part["axes"]
        ox_dm = ox * scale_dm
        oy_dm = oy * scale_dm - anchor_y
        oz_dm = oz * scale_dm
        ou = ox_dm * rx + oy_dm * ry + oz_dm * rz
        ov = ox_dm * ux + oy_dm * uy + oz_dm * uz
        ux_step = (ax[0] * rx + ax[1] * ry + ax[2] * rz) * scale_dm
        uy_step = (ay[0] * rx + ay[1] * ry + ay[2] * rz) * scale_dm
        uz_step = (az[0] * rx + az[1] * ry + az[2] * rz) * scale_dm
        vx_step = (ax[0] * ux + ax[1] * uy + ax[2] * uz) * scale_dm
        vy_step = (ay[0] * ux + ay[1] * uy + ay[2] * uz) * scale_dm
        vz_step = (az[0] * ux + az[1] * uy + az[2] * uz) * scale_dm
        half_u = 0.5 * (abs(ux_step) + abs(uy_step) + abs(uz_step))
        half_v = 0.5 * (abs(vx_step) + abs(vy_step) + abs(vz_step))
        for z in range(nz):
            zf = z + 0.5
            zoff = z * ny * nx
            zu = ou + zf * uz_step
            zv = ov + zf * vz_step
            for y in range(ny):
                off = zoff + y * nx
                trimmed = raw[off : off + nx].lstrip(b"\x00")
                if not trimmed:
                    continue
                x0 = nx - len(trimmed)
                x1 = x0 + len(trimmed.rstrip(b"\x00")) - 1
                yf = y + 0.5
                yu = zu + yf * uy_step
                yv = zv + yf * vy_step
                u0 = yu + (x0 + 0.5) * ux_step
                v0 = yv + (x0 + 0.5) * vx_step
                if x0 == x1:
                    u_lo = u_hi = u0
                    v_lo = v_hi = v0
                else:
                    u1 = yu + (x1 + 0.5) * ux_step
                    v1 = yv + (x1 + 0.5) * vx_step
                    if u0 <= u1:
                        u_lo, u_hi = u0, u1
                    else:
                        u_lo, u_hi = u1, u0
                    if v0 <= v1:
                        v_lo, v_hi = v0, v1
                    else:
                        v_lo, v_hi = v1, v0
                if u_lo - half_u < u_min:
                    u_min = u_lo - half_u
                if u_hi + half_u > u_max:
                    u_max = u_hi + half_u
                if v_lo - half_v < v_min:
                    v_min = v_lo - half_v
                if v_hi + half_v > v_max:
                    v_max = v_hi + half_v
    if pos != len(data) or u_min > u_max:
        raise ValueError(f"{kind}: invalid occupied volume")
    return base_h_dm, u_min, u_max, v_min, v_max


def camera_zoom(bounds, kind=None):
    base_h_dm, u_min, u_max, v_min, v_max = bounds
    u_span = u_max - u_min
    v_span = v_max - v_min
    scale = WIN_H / base_h_dm
    floor_zoom = fleet_release.CAMERAS.get(kind, MIN_ZOOM) if kind else MIN_ZOOM
    zoom = max(
        MIN_ZOOM,
        floor_zoom,
        scale * u_span / TARGET_W,
        scale * v_span / TARGET_H,
        scale * max(0.0, u_max) / MAX_SIDE_PX,
        scale * max(0.0, -u_min) / MAX_SIDE_PX,
        scale * max(0.0, v_max) / MAX_ABOVE_PX,
        scale * max(0.0, -v_min) / MAX_BELOW_PX,
    )
    return round(zoom, 2)


def part_extents_dm(grid, kind):
    parts = json.loads((grid / f"{kind}.json").read_bytes())
    if not parts:
        raise ValueError(f"{kind}: empty grid json")
    scale_dm = parts[0]["mm"] / 100.0
    max_xz = 0.0
    max_y = 0.0
    for part in parts:
        nx, ny, nz = part["size"]
        ox, oy, oz = part["origin"]
        ax, ay, az = part["axes"]
        for sx in (0, nx):
            for sy in (0, ny):
                for sz in (0, nz):
                    x = (ox + sx * ax[0] + sy * ay[0] + sz * az[0]) * scale_dm
                    y = (oy + sx * ax[1] + sy * ay[1] + sz * az[1]) * scale_dm
                    z = (oz + sx * ax[2] + sy * ay[2] + sz * az[2]) * scale_dm
                    if abs(x) > max_xz:
                        max_xz = abs(x)
                    if abs(z) > max_xz:
                        max_xz = abs(z)
                    if y > max_y:
                        max_y = y
    return max_xz, max_y


def scene_dimensions(kind, base_h_dm, zoom, max_xz_dm, max_y_dm):
    screen_h_dm = base_h_dm * zoom
    if kind in fleet_release.LARGE or screen_h_dm >= 240.0 or max_xz_dm >= 140.0:
        side = 1088
    elif screen_h_dm >= 170.0 or max_xz_dm >= 90.0:
        side = 832
    else:
        side = 512
    min_height = max(384, int(80 + max_y_dm + 160))
    height = ((min_height + 63) // 64) * 64
    if kind == "Walker04":
        height = max(height, 768)
    return side, height


def is_valid_image(path, magic):
    if not path.is_file() or path.stat().st_size < len(magic):
        return False
    with path.open("rb") as fh:
        return fh.read(len(magic)) == magic


def crop_image(src_png, dst_jpg):
    with tempfile.TemporaryDirectory(prefix="crop_", dir=str(dst_jpg.parent)) as tmp_dir:
        tmp_jpg = Path(tmp_dir) / "crop.jpg"
        cmd = [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
            "-threads", "2", "-i", str(src_png), "-vf", CROP_FILTER,
            "-frames:v", "1", "-q:v", CROP_QUALITY, str(tmp_jpg),
        ]
        res = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
            timeout=60,
            **hidden_kwargs(),
        )
        if res.returncode != 0 or not is_valid_image(tmp_jpg, b"\xff\xd8"):
            detail = (res.stderr or res.stdout or "").strip()[-400:]
            raise RuntimeError(f"ffmpeg crop failed for {src_png}: {detail}")
        os.replace(tmp_jpg, dst_jpg)


def capture_side(exe, exe_hash, scene_path, scene_hash, zoom, side_dir, resume):
    side_dir.mkdir(parents=True, exist_ok=True)
    raw_png, crop_jpg, meta_path = side_dir / "0000.png", side_dir / "crop.jpg", side_dir / "meta.json"
    zoom_tag = f"{zoom:.2f}"
    if resume and meta_path.is_file() and is_valid_image(raw_png, b"\x89PNG\r\n\x1a\n"):
        try:
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            meta = {}
        if not isinstance(meta, dict):
            meta = {}
        saved_zoom = meta.get("zoom")
        zoom_ok = (
            isinstance(saved_zoom, (int, float))
            and not isinstance(saved_zoom, bool)
            and f"{saved_zoom:.2f}" == zoom_tag
        )
        if (
            meta.get("exe_sha256") == exe_hash
            and meta.get("scene_sha256") == scene_hash
            and zoom_ok
        ):
            if not is_valid_image(crop_jpg, b"\xff\xd8"):
                crop_image(raw_png, crop_jpg)
            return True
    with tempfile.TemporaryDirectory(prefix="stage_", dir=str(side_dir)) as stage_dir:
        stage = Path(stage_dir)
        env = os.environ.copy()
        env.update(ENV_OVERRIDES)
        cmd = [
            str(exe), "--range", str(scene_path), "--view", "exposed", "--zoom", zoom_tag,
            "--skip-menu", "--compute-workers", "2", "--physics-workers", "2", "--nav-workers", "2",
            "--fps-limit", "200", "--window", f"{WIN_W},{WIN_H}", "--profile-background",
            "--capture", str(stage), "--paused", "--frames", "2",
        ]
        res = subprocess.run(
            cmd,
            cwd=str(ROOT),
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
            timeout=TIMEOUT_SEC,
            **hidden_kwargs(),
        )
        staged_png = stage / "0000.png"
        if res.returncode != 0 or not is_valid_image(staged_png, b"\x89PNG\r\n\x1a\n"):
            detail = (res.stderr or res.stdout or "").strip()[-600:]
            raise RuntimeError(f"Capture failed ({exe.name}, rc={res.returncode}): {detail}")
        tmp_jpg = stage / "crop.jpg"
        crop_image(staged_png, tmp_jpg)
        tmp_meta = stage / "meta.json"
        tmp_meta.write_text(
            json.dumps({"exe_sha256": exe_hash, "scene_sha256": scene_hash, "zoom": zoom}, indent=2),
            encoding="utf-8",
        )
        os.replace(staged_png, raw_png)
        os.replace(tmp_jpg, crop_jpg)
        os.replace(tmp_meta, meta_path)
    return False


HTML_TEMPLATE = """<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Сравнение моделей</title>
<style>
:root{--bg:#0d1117;--panel:#151b24;--line:#263244;--text:#e8eef7;--muted:#90a0b7;--accent:#4cc9f0;--pos:50%}
*{box-sizing:border-box}body{margin:0;background:radial-gradient(circle at top,#172131,var(--bg) 55%);color:var(--text);font:15px/1.45 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;min-height:100vh}
main{max-width:1200px;margin:0 auto;padding:18px 16px 28px}
.top{display:flex;justify-content:space-between;align-items:flex-end;gap:12px;flex-wrap:wrap;margin-bottom:14px}
h1{margin:0;font-size:24px;letter-spacing:.01em}.sub{margin:3px 0 0;color:var(--muted);font-size:14px}
.count{background:var(--panel);border:1px solid var(--line);border-radius:999px;padding:5px 12px;color:var(--muted);font-size:13px;font-variant-numeric:tabular-nums}
.filters{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:10px}
.filters button{display:inline-flex;align-items:center;gap:6px;background:var(--panel);color:var(--text);border:1px solid var(--line);border-radius:999px;padding:6px 12px;font:inherit;font-size:14px;cursor:pointer;transition:border-color .15s,background .15s}
.filters button:hover:not(:disabled){border-color:var(--accent)}
.filters button.active{background:#1b2b3d;border-color:var(--accent);color:#fff}
.filters button:disabled{opacity:.42;cursor:not-allowed}
.filters .n{color:var(--muted);font-size:12px;font-variant-numeric:tabular-nums}
.filters button.active .n{color:var(--accent)}
.tabs{display:flex;flex-wrap:wrap;gap:5px;margin-bottom:14px}
.tabs button,.nav button{background:var(--panel);color:var(--text);border:1px solid var(--line);border-radius:9px;padding:6px 10px;font:inherit;font-size:14px;cursor:pointer;transition:border-color .15s,background .15s}
.tabs button:hover,.nav button:hover:not(:disabled){border-color:var(--accent)}
.tabs button.active{background:#1b2b3d;border-color:var(--accent);color:#fff}
.nav button:disabled{opacity:.45;cursor:not-allowed}
.mobile-pick{display:none;width:100%;margin-bottom:12px;background:var(--panel);color:var(--text);border:1px solid var(--line);border-radius:10px;padding:10px 12px;font:inherit}
.card{background:rgba(21,27,36,.92);border:1px solid var(--line);border-radius:16px;padding:14px;box-shadow:0 16px 40px rgba(0,0,0,.38)}
.meta{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap;margin-bottom:12px}
.title-row{display:flex;align-items:baseline;gap:8px;flex-wrap:wrap}
.title-row strong{font-size:19px}.role{color:var(--muted);font-size:14px}.tag{font-size:12px;color:#ffd180;background:#2b2111;border:1px solid #6b4e1d;border-radius:6px;padding:2px 7px}.orig{font-family:ui-monospace,Consolas,monospace;font-size:12px;color:var(--accent);background:#102232;border:1px solid #1f445c;border-radius:6px;padding:2px 7px}
.nav{display:flex;gap:8px}
.stage{position:relative;width:100%;aspect-ratio:1160/692;overflow:hidden;border-radius:12px;background:#080b10;border:1px solid var(--line);touch-action:none;cursor:ew-resize;user-select:none}
.layer{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;pointer-events:none;-webkit-user-drag:none}
.layer.old{clip-path:inset(0 calc(100% - var(--pos)) 0 0)}
.divider{position:absolute;top:0;bottom:0;left:var(--pos);width:2px;background:rgba(255,255,255,.94);transform:translateX(-1px);pointer-events:none;box-shadow:0 0 12px rgba(0,0,0,.7)}
.handle{position:absolute;top:50%;left:50%;width:40px;height:40px;border-radius:50%;transform:translate(-50%,-50%);background:rgba(13,17,23,.86);border:2px solid #fff;color:#fff;display:grid;place-items:center;font-size:17px;box-shadow:0 4px 16px rgba(0,0,0,.55)}
.badge{position:absolute;top:12px;padding:4px 10px;border-radius:999px;background:rgba(10,14,20,.76);border:1px solid rgba(255,255,255,.18);color:#fff;font-size:13px;font-weight:600;pointer-events:none;backdrop-filter:blur(4px)}
.badge.before{left:12px}.badge.after{right:12px}
.axis{display:grid;grid-template-columns:auto 1fr auto;align-items:center;gap:12px;margin-top:12px;color:var(--muted);font-size:13px}
input[type=range]{width:100%;accent-color:var(--accent);cursor:pointer;height:24px}
.hint{margin:10px 0 0;color:var(--muted);font-size:13px;text-align:center}
@media(max-width:720px){main{padding:12px 10px 22px}.filters button{padding:5px 10px;font-size:13px}.tabs{display:none}.mobile-pick{display:block}.card{padding:10px}h1{font-size:20px}.handle{width:34px;height:34px;font-size:15px}}
</style>
</head>
<body>
<main>
  <header class="top">
    <div><h1>Сравнение моделей</h1><p class="sub">Один и тот же ракурс на паузе, потяните линию или ползунок</p></div>
    <div class="count" id="counter"></div>
  </header>
  <div class="filters" id="filters" role="group" aria-label="Категории моделей"></div>
  <nav class="tabs" id="tabs" aria-label="Выбор модели"></nav>
  <select class="mobile-pick" id="picker" aria-label="Выбор модели"></select>
  <section class="card">
    <div class="meta">
      <div class="title-row"><strong id="title"></strong><span class="role" id="role"></span><span class="tag" id="tag" hidden></span><span class="orig" id="orig"></span></div>
      <div class="nav"><button type="button" id="prev">&lsaquo; Назад</button><button type="button" id="next">Вперёд &rsaquo;</button></div>
    </div>
    <div class="stage" id="stage">
      <img class="layer" id="imgNew" alt="" draggable="false">
      <img class="layer old" id="imgOld" alt="" draggable="false">
      <div class="divider"><div class="handle">&harr;</div></div>
      <span class="badge before">До</span>
      <span class="badge after">После</span>
    </div>
    <div class="axis">
      <span>До</span>
      <input type="range" id="range" min="0" max="100" step="0.1" value="50" aria-label="Положение разделителя">
      <span>После</span>
    </div>
    <p class="hint">Клавиши влево и вправо переключают модели в текущем фильтре</p>
  </section>
</main>
<script>
const CATEGORIES=__CATEGORIES__;
const ITEMS=__DATA__;
const $=id=>document.getElementById(id);
const stage=$("stage"),range=$("range"),filters=$("filters"),tabs=$("tabs"),picker=$("picker"),prev=$("prev"),next=$("next"),tag=$("tag");
let activeCat="all",visible=[],idx=0,activePtr=null;
const listFor=cat=>cat==="all"?ITEMS.slice():ITEMS.filter(it=>it.category===cat);
const setPos=v=>{
  if(!Number.isFinite(v))return;
  const p=Math.max(0,Math.min(100,v));
  stage.style.setProperty("--pos",p.toFixed(2)+"%");
  range.value=p.toFixed(1);
};
const show=n=>{
  if(!visible.length)return;
  idx=((n%visible.length)+visible.length)%visible.length;
  const it=visible[idx];
  $("imgNew").src=it.newSrc;$("imgNew").alt=it.name+" после";
  $("imgOld").src=it.oldSrc;$("imgOld").alt=it.name+" до";
  $("title").textContent=it.name;$("role").textContent=it.role;$("orig").textContent=it.kind;
  tag.hidden=!it.direct;
  tag.textContent=it.direct?"Независимая модель GLB":"";
  $("counter").textContent=activeCat==="all"
    ?(idx+1)+" / "+visible.length
    :(idx+1)+" / "+visible.length+", всего "+ITEMS.length;
  picker.value=String(idx);
  [...tabs.children].forEach((b,i)=>{
    const on=i===idx;
    b.classList.toggle("active",on);
    b.setAttribute("aria-pressed",on?"true":"false");
  });
};
const renderList=()=>{
  tabs.textContent="";
  picker.textContent="";
  visible.forEach((it,i)=>{
    const b=document.createElement("button");
    b.type="button";
    b.textContent=it.name;
    b.onclick=()=>show(i);
    tabs.appendChild(b);
    const o=document.createElement("option");
    o.value=String(i);
    o.textContent=it.name+" ("+it.kind+")";
    picker.appendChild(o);
  });
  prev.disabled=next.disabled=visible.length<2;
};
const setCategory=cat=>{
  const nextList=listFor(cat);
  if(!nextList.length)return;
  const currentKind=visible[idx]?visible[idx].kind:null;
  activeCat=cat;
  visible=nextList;
  [...filters.children].forEach(b=>{
    const on=b.dataset.cat===activeCat;
    b.classList.toggle("active",on);
    b.setAttribute("aria-pressed",on?"true":"false");
  });
  renderList();
  const keep=currentKind===null?-1:visible.findIndex(it=>it.kind===currentKind);
  show(keep>=0?keep:0);
};
CATEGORIES.forEach(([cat,label])=>{
  const count=listFor(cat).length;
  const b=document.createElement("button");
  b.type="button";
  b.dataset.cat=cat;
  b.disabled=count===0;
  b.append(document.createTextNode(label+" "));
  const n=document.createElement("span");
  n.className="n";
  n.textContent=String(count);
  b.appendChild(n);
  b.onclick=()=>setCategory(cat);
  filters.appendChild(b);
});
const move=x=>{const r=stage.getBoundingClientRect();if(r.width>0)setPos((x-r.left)/r.width*100);};
const endDrag=e=>{if(activePtr!==null&&e.pointerId===activePtr)activePtr=null;};
stage.addEventListener("pointerdown",e=>{
  if(e.pointerType==="mouse"&&e.button!==0)return;
  e.preventDefault();
  activePtr=e.pointerId;
  try{stage.setPointerCapture(e.pointerId);}catch(_){}
  move(e.clientX);
});
stage.addEventListener("pointermove",e=>{if(activePtr!==null&&e.pointerId===activePtr)move(e.clientX);});
stage.addEventListener("pointerup",endDrag);
stage.addEventListener("pointercancel",endDrag);
stage.addEventListener("lostpointercapture",endDrag);
stage.addEventListener("dblclick",()=>setPos(50));
range.addEventListener("input",()=>setPos(parseFloat(range.value)));
prev.onclick=()=>show(idx-1);
next.onclick=()=>show(idx+1);
picker.onchange=()=>show(Number(picker.value));
window.addEventListener("keydown",e=>{
  if(e.altKey||e.ctrlKey||e.metaKey||visible.length<2)return;
  if(e.key==="PageUp"){e.preventDefault();show(idx-1);return;}
  if(e.key==="PageDown"){e.preventDefault();show(idx+1);return;}
  if(document.activeElement===range||document.activeElement===picker)return;
  if(e.key==="ArrowLeft"){e.preventDefault();show(idx-1);}
  else if(e.key==="ArrowRight"){e.preventDefault();show(idx+1);}
});
setPos(50);setCategory("all");
</script>
</body>
</html>
"""


def build_gallery(root):
    items = []
    for kind, name, role, category in MODEL_SPECS:
        old_jpg, new_jpg = root / kind / "old" / "crop.jpg", root / kind / "new" / "crop.jpg"
        if is_valid_image(old_jpg, b"\xff\xd8") and is_valid_image(new_jpg, b"\xff\xd8"):
            items.append({
                "kind": kind,
                "name": name,
                "role": role,
                "category": category,
                "direct": kind in DIRECT_GLB,
                "oldSrc": "data:image/jpeg;base64," + base64.b64encode(old_jpg.read_bytes()).decode("ascii"),
                "newSrc": "data:image/jpeg;base64," + base64.b64encode(new_jpg.read_bytes()).decode("ascii"),
            })
    if not items:
        raise RuntimeError(f"No completed old/new image pairs found in {root}")
    categories_payload = json.dumps(CATEGORIES, ensure_ascii=False).replace("</", "<\\/")
    items_payload = json.dumps(items, ensure_ascii=False).replace("</", "<\\/")
    out_html = root / "Refit.html"
    tmp_html = root / "Refit.tmp.html"
    html = (
        HTML_TEMPLATE
        .replace("__CATEGORIES__", categories_payload)
        .replace("__DATA__", items_payload)
    )
    tmp_html.write_text(html, encoding="utf-8")
    os.replace(tmp_html, out_html)
    return out_html, len(items)


def parse_args():
    ap = argparse.ArgumentParser(
        description="Render aligned old/new unit and building photos and build Refit.html."
    )
    ap.add_argument("--root", required=True, help="Output directory for per-unit captures and Refit.html")
    ap.add_argument("--old", required=True, help="Path to old game executable")
    ap.add_argument("--new", required=True, help="Path to new game executable")
    ap.add_argument("--only", help="Comma-separated subset of unit or building kinds to capture")
    ap.add_argument("--grid", default="out/armada/grid-Q", help="Directory with studio-volume .json/.bin grids")
    ap.add_argument("--resume", action="store_true", help="Reuse cached captures matching exe hash, scene hash, and zoom")
    return ap.parse_args()


def main():
    args = parse_args()
    root = Path(args.root).resolve()
    validate_root(root)
    old_exe, new_exe = Path(args.old).resolve(), Path(args.new).resolve()
    for label, path in (("--old", old_exe), ("--new", new_exe)):
        if not path.is_file():
            raise FileNotFoundError(f"{label} executable not found: {path}")
    grid = Path(args.grid)
    grid = (ROOT / grid).resolve() if not grid.is_absolute() and (ROOT / grid).is_dir() else grid.resolve()
    if not grid.is_dir():
        raise FileNotFoundError(f"Grid directory not found: {grid}")
    if not shutil.which("ffmpeg"):
        raise RuntimeError("ffmpeg not found on PATH")
    if args.only:
        wanted = {item.strip() for item in args.only.split(",") if item.strip()}
        unknown = sorted(wanted - set(MODEL_MAP))
        if unknown:
            raise ValueError(f"Unknown model kinds: {', '.join(unknown)}")
        selected = [kind for kind, *_ in MODELS if kind in wanted]
    else:
        selected = [kind for kind, *_ in MODELS]
    root.mkdir(parents=True, exist_ok=True)
    old_hash, new_hash = sha256_file(old_exe), sha256_file(new_exe)
    for kind in selected:
        bounds = projected_bounds_dm(grid, kind)
        zoom = camera_zoom(bounds, kind)
        max_xz_dm, max_y_dm = part_extents_dm(grid, kind)
        side, height = scene_dimensions(kind, bounds[0], zoom, max_xz_dm, max_y_dm)
        scene_text = fleet_release.layout([(kind, side // 2, side // 2, 2)], side, height)
        scene_hash = hashlib.sha256(scene_text.encode("utf-8")).hexdigest()
        kind_dir = root / kind
        kind_dir.mkdir(parents=True, exist_ok=True)
        scene_path = kind_dir / "scene.ron"
        if not scene_path.is_file() or scene_path.read_text(encoding="utf-8") != scene_text:
            tmp_scene = kind_dir / "scene.tmp.ron"
            tmp_scene.write_text(scene_text, encoding="utf-8")
            os.replace(tmp_scene, scene_path)
        old_cached = capture_side(old_exe, old_hash, scene_path, scene_hash, zoom, kind_dir / "old", args.resume)
        new_cached = capture_side(new_exe, new_hash, scene_path, scene_hash, zoom, kind_dir / "new", args.resume)
        print(
            f"{kind}: zoom={zoom:.2f} side={side} height={height} "
            f"old={'cached' if old_cached else 'captured'} "
            f"new={'cached' if new_cached else 'captured'}"
        )
    out_html, count = build_gallery(root)
    print(f"Wrote {out_html} ({count} models)")


if __name__ == "__main__":
    main()
