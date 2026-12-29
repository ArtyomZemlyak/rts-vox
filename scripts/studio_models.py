"""Original Studio solids. X forward, Y up, Z across. Upper bounds are exclusive."""

from copy import deepcopy
from functools import lru_cache
from hashlib import sha256
from itertools import groupby
import json
from pathlib import Path

# Each builder returns a new editable model. Keep render-only colours separate
# from the physical materials in the scene. 'foliage' is Studio's tree convention.
PALETTE = {
    "wood": "#a37950", "foliage": "#397865", "glass": "#76d5dd", "steel": "#53697c",
    "concrete": "#bac4c3", "rock": "#697789", "ore": "#d48547", "sand": "#d6ba84",
    "soil": "#79624e", "Plate": "#6e889d", "Gun": "#384855", "Optic": "#59edf2",
    "Rubber": "#283844", "Core": "#ffc157", "Steel": "#9aaeb8", "Energy": "#f19141",
    "Ivory": "#e4e4d9",
}

MODELS = {}


def entry(key, family, title, description, tags, variants, scales=(1, 2), *, kind="object", step=None):
    def register(fn):
        if key in MODELS:
            raise ValueError(f"duplicate library key {key}")
        MODELS[key] = (dict(id=key, family=family, title=title, description=description,
                            tags=tags.split(), variants=["default", *variants.split()],
                            scales=list(scales), type=kind, step=step), fn)
        return fn
    return register


def source(key, variant):
    card, builder = MODELS[key]
    if card["type"] == "stock":
        return deepcopy(_foundry(card["kind"]))
    parts = []

    def box(material, x, y, z, u, v, w, owner=None, *, role="Armour"):
        if material not in PALETTE or not (x < u and y < v and z < w):
            raise ValueError(f"invalid solid in {key}/{variant}")
        part = dict(min=[x, y, z], max=[u, v, w], material=material)
        if owner:
            part["owner"] = owner
        if card["type"] != "object":
            part["role"] = role
        parts.append(part)

    attrs = builder(box, variant) or {}
    origin = [min(p["min"][axis] for p in parts) for axis in range(3)]
    if origin[1] or (any(origin) and card["type"] != "object"):
        raise ValueError(f"misaligned root for {key}")
    for part in parts:
        for face in ("min", "max"):
            part[face] = [a - b for a, b in zip(part[face], origin)]
    size = [max(p["max"][axis] for p in parts) for axis in range(3)]
    if max(size) > 64 or (card["type"] != "object" and (size[0] % 2 or size[2] % 2)):
        raise ValueError(f"unsupported model grid {key}: {size}")
    return dict(parts=parts, size=size, step=list(card["step"] or size[::2]), **attrs)


@entry("crag", "nature", "Расколотый утёс", "Три косых пласта с осыпью у подножия.",
       "скала камень осыпь cliff stone rock", "ore weathered", (1, 2, 3))
def crag(b, v):
    for i, (x, z, w, d, h) in enumerate(((0, 8, 15, 24, 21), (15, 0, 18, 29, 36), (33, 5, 13, 20, 27))):
        if v == "weathered":
            h -= (6, 12, 11)[i]
        b("rock", x, 0, z, x+w, h//2, z+d, f"crag_bed_q{i}")
        b("rock", x+2, h//2, z+1, x+w, h-4, z+d-3, f"crag_blade_q{i}")
        b("rock", x+4, h-4, z+2, x+w-1, h, z+d-5, f"crag_cap_q{i}")
        b("ore" if v == "ore" else "rock", x+3, 0, z+d, x+w-3, 4+i, z+d+5,
          f"fab_heap_q{i}" if v == "ore" else f"crag_chip_q{i}")
    b("rock", 26, 0, 35, 33, 3, 39, "crag_chip_q3")
    b("rock", 35, 0, 32, 42, 4, 35, "crag_cap_q1")


@entry("erratic", "nature", "Валун с осыпью", "Широкое основание и сдвинутая вершина.",
       "валун камень гранит boulder stone scree", "split flat", (1, 2, 3))
def erratic(b, v):
    h = 7 if v == "flat" else 15
    b("rock", 0, 0, 3, 23, 4, 19, "crag_bed_q3")
    b("rock", 4, 0, 0, 19, 4, 3, "crag_bed_q1")
    b("rock", 2, 4, 2, 15 if v == "split" else 21, h, 17,
      "crag_bed_q2" if v == "flat" else "crag_blade_q1")
    b("rock", 6, h, 4, 14 if v == "split" else 20, h+3, 14, "crag_cap_q3")
    if v == "split":
        b("rock", 17, 4, 5, 23, 11, 15, "crag_chip_q0")
    b("rock", 24, 0, 9, 28, 3, 13, "crag_chip_q2")
    b("rock", 17, 0, 20, 20, 2, 22, "crag_chip_q1")


@entry("pine", "nature", "Горная сосна", "Ствол и три яруса. Для WKM3 все четыре блока образуют одно дерево.",
       "дерево хвоя сосна лес pine tree canopy", "fir young", (1, 2, 3))
def pine(b, v):
    radius, top, bare = {"default": (12, 54, 18), "fir": (14, 60, 9), "young": (8, 32, 8)}[v]
    b("wood", radius-2, 0, radius-2, radius+2, bare, radius+2, "pine")
    for i, inset in enumerate((0, radius//4, radius//2)):
        b("foliage", inset, bare+(top-bare)*i//3, inset,
          2*radius-inset, bare+(top-bare)*(i+1)//3, 2*radius-inset, "pine")


@entry("windfall", "nature", "Бурелом", "Поваленные стволы, обломанные сучья и высокий пень.",
       "деревья бревно пень древесина forest logs stump", "snag")
def windfall(b, v):
    b("wood", 0, 0, 4, 31, 5, 9, "shore_log_q0")
    b("wood", 6, 5, 5, 8, 11, 7, "shore_branch_q3")
    b("wood", 21, 2, 1, 23, 4, 4, "shore_root_q3")
    b("wood", 32, 0, 8, 40, 12 if v == "snag" else 6, 16,
      "shore_snag_q0" if v == "snag" else "shore_stump_q0")
    b("wood", 35, 0, 6, 38, 3, 8, "shore_root_q3")
    b("wood", 30, 0, 11, 32, 4, 14, "shore_root_q2")
    if v == "snag":
        b("wood", 34, 12, 9, 39, 25, 14, "shore_branch_q1")
        b("wood", 31, 17, 10, 34, 20, 12, "shore_root_q2")
    else:
        b("wood", 7, 0, 11, 26, 4, 15, "shore_log_q2")


@entry("bank", "shore", "Кромка отмели", "Три уступа песка с выступающими камнями. Сухой берег.",
       "песок пляж отмель берег shore sand bank", "shingle basalt", (1, 2, 3), step=(48, 32))
def bank(b, v):
    for i, length in enumerate((26, 31, 23, 28)):
        x = i*12
        beach = "shore_shoal_q0" if v == "shingle" else ("shore_strand_q0", "shore_drift_q0")[i % 2]
        b("sand" if v != "basalt" else "rock", x, 0, 0, x+12, 2, length,
          beach if v != "basalt" else f"crag_bed_q{i}")
        b("sand" if v == "default" else "rock", x, 2, 0, x+12, 4, length-10,
          "shore_berm_q0" if v == "default" else f"crag_bed_q{3-i}")
        b("rock", x+1, 4, 1, x+10, 6+(i*3 % 4)+(7 if v == "basalt" else 0), length-16,
          f"crag_cap_q{i}" if v == "basalt" else f"crag_chip_q{i}")
        if v == "shingle":
            b("rock", x+4, 2, length-5, x+8, 4, length-2, f"crag_chip_q{3-i}")


@entry("jetty", "shore", "Свайный причал", "Сквозные опоры, парные балки настила и швартовые тумбы.",
       "вода порт дерево сваи мост настил pier wharf dock", "fender", (1, 2), step=(48, 32))
def jetty(b, v):
    for x in (4, 38):
        for z in (3, 23):
            b("wood", x, 0, z, x+6, 19, z+6, "shore_pile_q0")
        b("steel", x-1, 19, 2, x+7, 22, 30, "shore_girder_q1")
    b("wood", 0, 22, 1, 48, 25, 31, "shore_boards_q0")
    for x in (4, 40):
        b("steel", x, 25, 24, x+4, 29, 28, "shore_bollard_q0")
        b("steel", x-1, 29, 23, x+5, 30, 29, "shore_rim_q0")
    if v == "fender":
        for x in (6, 19, 32):
            b("wood", x, 10, 31, x+5, 27, 33, "shore_fender_q0")


@entry("breakwater", "shore", "Волнолом", "Ряд сцепленных крестообразных бетонных блоков.",
       "дамба вода берег бетон wave barrier seawall", "weathered", (1, 2, 3), step=(48, 24))
def breakwater(b, v):
    for i in range(3):
        x, z = i*16, (i % 2)*5
        b("concrete", x+5, 0, z, x+11, 6, z+17, "shore_arm_q1")
        b("concrete", x, 6, z+5, x+16, 11, z+11, "shore_arm_q0")
        broken = v == "weathered" and i != 1
        b("concrete", x+5, 11, z+5, x+11, 13 if broken else 19, z+11,
          f"shore_spall_q{i}" if broken else f"shore_crown_q{i}")


def tank(b, x, z, h):
    # One continuous vessel. The two end skins share a 180-degree rotation.
    for dx, w, inset in ((0, 4, 4), (4, 12, 0), (16, 4, 4)):
        skin = {0: "cheek_q2", 4: "body_q0", 16: "cheek_q0"}[dx]
        b("concrete", x+dx, 3, z+inset, x+dx+w, h, z+20-inset, f"fab_{skin}")
    for y in (5, h-4):
        for zz in (z-1, z+20):
            b("steel", x+3, y, zz, x+17, y+2, zz+1,
              "fab_tie_q0" if zz > z else "fab_tie_q2")
    b("steel", x+3, h, z+3, x+17, h+2, z+17, "fab_dome_q0")
    b("steel", x+7, h+2, z+7, x+13, h+5, z+13, "fab_hatch_q0")


@entry("cistern", "industry", "Каскад цистерн", "Два резервуара разной высоты с общей подачей.",
       "трубы топливо бак хранилище refinery silo tank", "twin")
def cistern(b, v):
    b("concrete", 0, 0, 0, 52, 3, 26, "fab_pad_q0")
    h = 36 if v == "twin" else 24
    tank(b, 2, 3, 36)
    tank(b, 30, 3, h)
    b("steel", 11, 41, 11, 14, 46, 14, "fab_riser_q0")
    b("steel", 39, h+5, 11, 42, 46, 14, "fab_riser_q0")
    b("steel", 11, 46, 11, 42, 49, 14, "fab_header_q0")


@entry("gantry", "industry", "Козловой кран", "Двойной ригель, кабина, лебёдка и подвес на двух тросах. Статичная модель.",
       "порт подъёмник завод груз кран crane cargo gantry", "loaded", (1, 2, 3))
def gantry(b, v):
    for x in (3, 53):
        b("concrete", x-2, 0, 0, x+10, 4, 32, "fab_pad_q1")
        for z in (2, 23):
            b("steel", x, 4, z, x+8, 12, z+7, "fab_socket_q0")
            b("steel", x+1, 12, z+1, x+7, 44, z+6, "fab_post_q0")
        b("steel", x, 44, 1, x+8, 48, 31, "fab_bearer_q1")
    for z in (4, 22):
        b("steel", 0, 48, z, 64, 54, z+6, "fab_bridge_q0")
        b("concrete", 0, 54, z, 64, 55, z+6, "fab_track_q0")
    b("steel", 46, 37, 1, 54, 40, 13, "fab_apron_q0")
    b("glass", 46, 40, 1, 53, 46, 13, "fab_cab_q0")
    b("steel", 45, 46, 0, 53, 48, 14, "fab_visor_q0")
    x = 22 if v == "loaded" else 33
    b("steel", x-6, 55, 5, x+6, 59, 27, "fab_crab_q0")
    b("concrete", x-4, 59, 10, x+4, 62, 22, "fab_winch_q0")
    for z in (12, 19):
        b("steel", x, 28, z, x+1, 55, z+1, "fab_rope_q0")
    b("steel", x-5, 25, 10, x+6, 28, 22, "fab_block_q0")
    if v == "loaded":
        b("wood", x-9, 13, 9, x+10, 25, 23, "fab_sling_q0")
        for xx in (x-5, x+3):
            b("steel", xx, 13, 8, xx+2, 25, 9, "fab_strap_q2")
    else:
        b("steel", x-1, 21, 15, x+1, 25, 17, "fab_swivel_q0")
        b("steel", x-1, 19, 15, x+4, 21, 17, "fab_hook_q0")


@entry("conduit", "industry", "Теплотрасса", "Две линии на опорах. Прямой участок и поворот в сторону +Z.",
       "труба коммуникации трубопровод pipe refinery", "elbow", (1, 2), step=(32, 32))
def conduit(b, v):
    for x in ((4,) if v == "elbow" else (4, 23)):
        b("concrete", x, 0, 6, x+5, 4, 26, "fab_pad_q1")
        b("steel", x+1, 4, 14, x+4, 16, 18, "fab_post_q0")
        b("steel", x, 16, 6, x+5, 19, 26, "fab_saddle_q1")
    for z in (9, 18):
        end = 32 if v != "elbow" else 32-z
        line = f"bend{end}" if v == "elbow" else "pipe"
        b("steel", 0, 19, z, end, 24, z+5, f"fab_{line}_q0")
        if v == "elbow":
            b("steel", end-5, 19, z+5, end, 24, 32, "fab_tail_q1")


@entry("pallet", "industry", "Грузовой поддон", "Штабель ящиков или открытая кассета с рудой.",
       "груз склад контейнер ящик cargo crate pallet", "ore stack", (1, 2, 3))
def pallet(b, v):
    b("wood", 0, 0, 0, 22, 2, 16, "fab_skid_q0")
    for x in (1, 12):
        h = 18 if v == "stack" and x == 1 else 10
        case = "skip" if v == "ore" else "crate"
        b("steel" if v == "ore" else "wood", x, 2, 1, x+9, h, 15, f"fab_{case}_q0")
        for z in (0, 15):
            b("steel", x+3, 2, z, x+5, h, z+1, "fab_strap_q0" if z else "fab_strap_q2")
        if v == "ore":
            b("ore", x+1, h, 2, x+8, h+3, 14, "fab_bed_q0")
            b("ore", x+2, h+3, 5, x+6, h+5, 11, "fab_heap_q0")


@entry("hangar", "base", "Сквозной ангар", "Два проёма, лестничная кровля со световым фонарём, парные боковые фермы.",
       "гараж цех завод ангар shelter factory industrial", "sealed", (1, 2, 3))
def hangar(b, v):
    for z in (2, 43):
        b("concrete", 1, 0, z, 59, 5, z+5, "arc_c_sill_q0")
        b("steel", 1, 5, z, 59, 30, z+5, "arc_s_hangar_q0" if z == 2 else "arc_s_hangar_q2")
        for x in (2, 19, 36, 53):
            zz = 0 if z == 2 else 48
            b("steel", x, 0, zz, x+5, 30, zz+2, "arc_s_fin_q0" if z == 2 else "arc_s_fin_q2")
    for x in (0, 56):
        b("steel", x, 30, 14, x+4, 34, 36, "arc_s_beam_q1")
        if v == "sealed":
            b("steel", x, 0, 7, x+4, 30, 43, "arc_s_door_q3" if x == 0 else "arc_s_door_q1")
    for z in (0, 36):
        b("steel", 0, 30, z, 60, 34, z+14, "arc_s_roof_q0" if z == 0 else "arc_s_roof_q2")
    b("concrete", 1, 34, 12, 59, 37, 38, "arc_c_keel_q0")
    b("glass", 6, 37, 19, 54, 41, 31, "arc_g_lantern_q0")
    b("steel", 4, 41, 17, 56, 43, 33, "arc_s_ridge_q0")


@entry("relay", "base", "Фазовая антенна", "Две стойки держат вогнутую решётку. Ось излучателя направлена к +X.",
       "антенна сигнал связь радар dish radar relay", "twin", (1, 2, 3))
def relay(b, v):
    b("concrete", 7, 0, 6, 33, 5, 40, "arc_c_base_q1")
    b("steel", 11, 5, 10, 29, 11, 36, "arc_s_hub_q0")
    for z in (12, 29):
        b("steel", 8, 11, z, 15, 34, z+5, "arc_s_yoke_q0" if z == 12 else "arc_s_yoke_q2")
    b("steel", 8, 34, 9, 15, 40, 37, "arc_s_beam_q1")
    for i, (x, z, y, h) in enumerate(((22, 0, 31, 17), (18, 7, 26, 26), (15, 14, 24, 31),
                                      (18, 32, 26, 26), (22, 39, 31, 17))):
        width = 18 if i == 2 else 7
        profile = ("wing_l", "panel_l", "focus", "panel_r", "wing_r")[i]
        b("concrete", x, y, z, x+5, y+h, z+width, f"arc_c_{profile}_q0")
        b("steel", x+5, y+h-2, z, x+6, y+h, z+width, "arc_s_rim_q1")
    for z in ((17, 27) if v == "twin" else (22,)):
        b("steel", 20, 39, z, 38, 41, z+2, "arc_s_feed_q0")
        b("glass", 38, 37, z-2, 42, 43, z+4, "arc_g_sensor_q0")


@entry("tower", "base", "Диспетчерская", "Высокая рубка с лентой остекления, смещённой шахтой и двумя маяками.",
       "пост башня диспетчер командный центр beacon tower control", "array", (1, 2, 3))
def tower(b, v):
    b("concrete", 4, 0, 5, 36, 4, 31, "arc_c_base_q0")
    b("concrete", 8, 4, 11, 24, 30, 25, "arc_c_riser_q0")
    for z in (8, 25):
        b("steel", 10, 4, z, 20, 30, z+3, "arc_s_fin_q0" if z == 8 else "arc_s_fin_q2")
    b("steel", 24, 4, 15, 29, 30, 21, "arc_s_fin_q1")
    b("steel", 4, 30, 6, 35, 34, 30, "arc_s_skirt_q0")
    b("concrete", 1, 34, 2, 41, 38, 34, "arc_c_apron_q0")
    b("glass", 4, 38, 4, 38, 46, 32, "arc_g_cabin_q0")
    for x in (1, 38):
        for z in (3, 30):
            b("steel", x, 38, z, x+3, 46, z+3, "arc_s_post_q0")
    b("steel", 0, 46, 0, 42, 49, 36, "arc_s_canopy_q0")
    b("concrete", 6, 49, 7, 25, 53, 29, "arc_c_cooler_q0")
    for z, h in ((10, 58), (24, 62)):
        b("steel", 10, 53, z, 13, h, z+3, "arc_s_mast_q0")
        b("glass", 10, h, z, 13, h+2, z+3, "arc_g_lamp_q0")
    if v == "array":
        for x in (27, 31, 35):
            b("steel", x, 49, 9, x+2, 57, 27, "arc_s_vane_q0")


@entry("wall", "modules", "Секция периметра", "Модуль 3,2 м с контрфорсами. Меняется только средняя полоса.",
       "оборона стена забор блок wall fortification", "slit glass", (1, 2, 3), step=(32, 16))
def wall(b, v):
    b("concrete", 0, 0, 4, 32, 10, 9, "arc_c_wall_q0")
    if v != "slit":
        b("glass" if v == "glass" else "concrete", 0, 10, 4, 32, 15, 8,
          "arc_g_band_q0" if v == "glass" else "arc_c_strip_q0")
    b("steel", 0, 15, 3, 32, 19, 9, "arc_s_beam_q0")
    for x in (0, 28):
        b("concrete", x, 0, 0, x+4, 5, 4, "arc_c_foot_q0")
        b("steel", x, 5, 1, x+4, 15, 4, "arc_s_stay_q0")
    b("concrete", 0, 19, 2, 32, 21, 10, "arc_c_cap_q0")


@entry("gate", "modules", "Ворота периметра", "Два шага стены. Проём шириной 4,8 м, высотой 2,8 м.",
       "ворота кпп проезд арка door gate arch", "closed", (1, 2, 3), step=(64, 16))
def gate(b, v):
    for x in (0, 56):
        b("concrete", x, 0, 0, x+8, 28, 12, "arc_c_pylon_q0")
        b("glass", x+1, 21, 12, x+7, 24, 13, "arc_g_band_q0")
    b("steel", 0, 28, 0, 64, 34, 12, "arc_s_portal_q0")
    b("concrete", 9, 34, 2, 55, 37, 10, "arc_c_cap_q0")
    if v == "closed":
        for x in (8, 32):
            b("steel", x, 0, 5, x+24, 28, 8, "arc_s_gate_q0")


@entry("corner", "modules", "Угол периметра", "Г-образная секция. Подключение стен по +X и +Z.",
       "ограда угол стена corner bend junction", "beacon", (1, 2, 3), step=(32, 32))
def corner(b, v):
    b("concrete", 0, 0, 0, 12, 24, 12, "arc_c_corner_q0")
    for x, z, u, w in ((12, 3, 32, 9), (3, 12, 9, 32)):
        turn = 0 if x == 12 else 1
        b("concrete", x, 0, z, u, 15, w, f"arc_c_wall_q{turn}")
        b("steel", x, 15, z, u, 19, w, f"arc_s_beam_q{turn}")
        b("concrete", x, 19, z, u, 21, w, f"arc_c_cap_q{turn}")
    if v == "beacon":
        b("steel", 3, 24, 3, 9, 28, 9, "arc_s_mast_q0")
        b("glass", 4, 28, 4, 8, 33, 8, "arc_g_lamp_q0")


@entry("bridge", "modules", "Секция эстакады", "Проезд вдоль +X между поручнями. Нижние опоры оставляют проход.",
       "мост настил переход опора bridge road deck", "open", (1, 2, 3), step=(48, 40))
def bridge(b, v):
    for z in (2, 30):
        b("concrete", 20, 0, z, 28, 18, z+8, "arc_c_pier_q0")
    b("steel", 18, 18, 0, 30, 22, 40, "arc_s_beam_q1")
    b("concrete", 0, 22, 0, 48, 25, 40, "arc_c_road_q0")
    if v == "default":
        for z in (0, 38):
            for x in (3, 23, 43):
                b("steel", x, 25, z, x+2, 32, z+2, "arc_s_post_q0")
            b("steel", 0, 32, z, 48, 34, z+2, "arc_s_rail_q0")


@entry("platform", "rail", "Погрузочный перрон", "Станционный пролёт 6 м. Плоская кромка пути со стороны +Z.",
       "поезд станция платформа перрон depot train rail", "shelter cargo", (1,), step=(60, 40))
def platform(b, v):
    b("concrete", 0, 0, 0, 60, 8, 26, "fab_plinth_q0")
    b("concrete", 0, 8, 0, 60, 11, 28, "fab_paving_q0")
    b("steel", 0, 8, 28, 60, 11, 30, "fab_edge_q0")
    if v == "shelter":
        for x in (7, 48):
            b("steel", x, 11, 3, x+5, 39, 8, "fab_post_q0")
            b("steel", x, 39, 1, x+5, 42, 26, "fab_bearer_q1")
        b("steel", 0, 42, 0, 60, 44, 28, "fab_canopy_q0")
        b("glass", 8, 44, 8, 52, 46, 12, "fab_skylight_q0")
    elif v == "cargo":
        for x in (4, 21, 38):
            b("wood", x, 11, 4, x+15, 24 if x == 21 else 18, 19, "fab_crate_q1")
            b("steel", x+6, 11, 19, x+9, 18, 20, "fab_strap_q0")


@entry("signal", "rail", "Сигнальная мачта", "Козырьки и световые секции. Не управляет движением.",
       "поезд семафор светофор train rail signal", "double", (1,), step=(60, 40))
def signal(b, v):
    b("concrete", 0, 0, 0, 10, 4, 12, "fab_pad_q0")
    b("steel", 3, 4, 4, 7, 26, 8, "fab_mast_q0")
    for z in ((0, 12) if v == "double" else (2,)):
        b("steel", 4, 26, z, 8, 47, z+8, "fab_head_q0")
        for y in (28, 35, 42):
            lens = {28: "green", 35: "amber", 42: "red"}[y]
            b("glass", 8, y, z+2, 10, y+3, z+6, f"fab_{lens}_q0")
            b("steel", 8, y+3, z+1, 13, y+4, z+7, "fab_hood_q0")
    if v == "double":
        b("steel", 4, 37, 8, 7, 41, 12, "fab_bearer_q1")


@entry("buffer", "rail", "Тупиковый упор", "Пара амортизаторов на поперечине. Ставится у торца пути.",
       "железная дорога поезд буфер упор rail stop train", "reinforced", (1,), step=(60, 40))
def buffer(b, v):
    for z in (3, 21):
        b("concrete", 0, 0, z, 17, 5, z+6, "fab_pad_q0")
        b("steel", 6, 5, z, 12, 15, z+6, "fab_socket_q0")
        if v == "reinforced":
            b("concrete", 2, 5, z, 6, 11, z+6, "fab_brace_q0")
        b("steel", 16, 10, z+1, 21, 14, z+5, "fab_ram_q0")
        b("steel", 21, 9, z, 23, 15, z+6, "fab_buffer_q0")
    b("steel", 12, 9, 0, 16, 16, 30, "fab_stop_q1")


@entry("hopper", "rail", "Рудный бункер", "Сужающийся бункер над проходом. Груз и выпуск статичны.",
       "руда погрузка поезд вагон hopper ore loader", "empty", (1,), step=(60, 80))
def hopper(b, v):
    for x in (6, 48):
        for z in (0, 52):
            b("concrete", x-2, 0, z, x+8, 5, z+8, "fab_pad_q0")
            b("steel", x, 5, z+1, x+6, 48, z+7, "fab_post_q0")
        b("steel", x, 48, 0, x+6, 52, 60, "fab_bearer_q1")
    b("steel", 0, 52, 8, 60, 56, 52, "fab_tray_q0")
    b("steel", 14, 47, 18, 46, 52, 42, "fab_throat_q0")
    b("steel", 21, 42, 22, 39, 47, 38, "fab_gate_q0")
    for x in (1, 55):
        b("concrete", x, 56, 9, x+4, 63, 51, "fab_liner_q1")
    for z in (9, 47):
        b("concrete", 5, 56, z, 55, 63, z+4, "fab_liner_q0")
    if v != "empty":
        b("ore", 5, 56, 13, 55, 61, 47, "fab_bed_q1")
        b("ore", 11, 61, 18, 49, 64, 42, "fab_heap_q1")


@entry("bastion", "base", "Командный узел", "Статичный корпус Base с защищённым ядром и рубкой наблюдения.",
       "штаб командование здание база ядро building base core", "uplink", kind="building")
def bastion(b, v):
    b("Steel", 2, 0, 2, 38, 4, 30)
    b("Plate", 5, 4, 5, 35, 17, 27)
    for x in (0, 32):
        for z in (0, 24):
            b("Ivory", x, 0, z, x+8, 13, z+8)
            b("Gun", x+1, 13, z+1, x+7, 15, z+7)
    b("Gun", 3, 17, 3, 37, 19, 29)
    b("Optic", 6, 19, 6, 34, 23, 26, role="Sensor")
    b("Ivory", 4, 23, 4, 36, 25, 28)
    b("Core", 17, 6, 13, 23, 12, 19, role="Core")
    b("Steel", 35, 4, 10, 36, 13, 22)
    for z in (10, 19):
        b("Energy", 36, 5, z, 37, 12, z+2)
    if v == "uplink":
        for z in (9, 20):
            b("Gun", 14, 25, z, 17, 33, z+3)
        b("Steel", 10, 33, 5, 21, 36, 27)
        for z in range(7, 26, 4):
            b("Ivory", 18, 36, z, 21, 40, z+2)
    else:
        b("Plate", 8, 25, 8, 23, 28, 24)
        for x in range(10, 23, 3):
            b("Gun", x, 28, 10, x+1, 29, 22)
    return dict(core_size=6)


@entry("stack", "base", "Силовой блок", "Шаблон Base с радиаторами и парой теплообменников. Не вырабатывает энергию.",
       "энергия станция здание радиатор reactor power station", "shield", kind="building")
def stack(b, v):
    b("Steel", 0, 0, 0, 32, 3, 28)
    b("Plate", 3, 3, 3, 29, 16, 25)
    b("Core", 13, 5, 11, 19, 11, 17, role="Core")
    for x in (4, 18):
        b("Gun", x, 16, 6, x+10, 19, 22)
        b("Steel", x+1, 19, 7, x+9, 32, 21)
        for y in (21, 25, 29):
            b("Energy", x, y, 6, x+10, y+1, 22)
        b("Ivory", x, 32, 6, x+10, 35, 22)
    for z in (1, 25):
        for x in range(4, 28, 4):
            b("Ivory", x, 3, z, x+2, 21 if v == "shield" else 13, z+2)
    return dict(core_size=6)


def treads(b, length, width, height, pads):
    for z in (0, width-4):
        b("Rubber", 3, 0, z, length-3, height, z+4)
        b("Rubber", 1, 2, z, length-1, height, z+4)
        b("Steel", 0, height, z, length, height+2, z+4)
        outer = z if z == 0 else z+3
        for x in range(4, length-4, pads):
            b("Gun", x, 1, outer, x+2, height-1, outer+1)


@entry("ranger", "units", "Тяжёлый дозор", "Шаблон Tank с кормовым двигателем и защищённым продольным стволом.",
       "гусеницы танк юнит шасси tank assault chassis", "energy kinetic", kind="unit")
def ranger(b, v):
    treads(b, 32, 22, 6, 5)
    b("Plate", 2, 3, 4, 31, 10, 18)
    b("Gun", 4, 10, 5, 27, 11, 17)
    b("Steel", 2, 4, 7, 10, 8, 15, role="Engine")
    b("Core", 14, 5, 9, 18, 9, 13, role="Core")
    b("Ivory", 12, 11, 5, 25, 16, 17)
    b("Plate", 14, 16, 7, 24, 18, 15)
    b("Optic", 18, 18, 8, 22, 20, 11, role="Sensor")
    b("Gun", 22, 13, 9, 40, 15, 13, role="Weapon")
    b("Steel", 25, 12, 8, 29, 16, 14, role="Weapon")
    if v == "energy":
        for x in (30, 33, 36):
            b("Energy", x, 12, 8, x+1, 16, 14, role="Weapon")
    elif v == "kinetic":
        b("Steel", 35, 12, 7, 40, 16, 15, role="Weapon")
        for z in (7, 14):
            b("Gun", 37, 12, z, 38, 16, z+1, role="Weapon")
    else:
        b("Gun", 37, 12, 8, 40, 16, 14, role="Weapon")
    for x in (4, 6, 8):
        b("Steel", x, 11, 7, x+1, 12, 15)
    for z in (2, 17):
        b("Ivory", 6, 8, z, 27, 10, z+3)
    # The last deck layer carries the three fixed exhaust slots at y=11.
    return dict(core_size=4, fuel=[6, 6, 11], rotating_at=12,
                barrel=dict(min=[22, 13, 9], max=[40, 15, 13]),
                loadout={"default": "Blast", "kinetic": "Kinetic", "energy": "Energy"}[v])


@entry("scout", "units", "Полевой разведчик", "Низкое гусеничное шасси с открытым оптическим блоком.",
       "разведка машина юнит шасси scout vehicle tank", "mast", kind="unit")
def scout(b, v):
    treads(b, 22, 16, 5, 4)
    b("Plate", 2, 2, 4, 21, 8, 12)
    b("Steel", 3, 4, 5, 8, 7, 11, role="Engine")
    b("Core", 10, 4, 6, 13, 7, 9, role="Core")
    b("Ivory", 4, 8, 3, 17, 10, 13)
    b("Gun", 8, 10, 5, 15, 13, 11)
    b("Steel", 13, 10, 6, 28, 12, 8, role="Weapon")
    h = 19 if v == "mast" else 14
    b("Steel", 8, 13, 7, 10, h, 9)
    b("Optic", 7, h, 5, 12, h+2, 11, role="Sensor")
    b("Energy", 19, 8, 5, 20, 9, 11)
    return dict(core_size=3, fuel=[4, 5, 8], rotating_at=10,
                barrel=dict(min=[13, 10, 6], max=[28, 12, 8]),
                loadout="Kinetic")


# Shipped single-frame VXM2 units. Frame centre and grid margins are
# significant even where the rear of the vehicle contains empty space.
FOUNDRY = Path(__file__).resolve().parents[1] / "data/asset-studio/foundry"
for key, kind, title in (
    ("eclipse", "EclipseT1", "Eclipse T1"),
    ("aegis", "AegisVortexT1", "Aegis Vortex T1"),
    ("behemoth", "BehemothT3", "Behemoth T3"),
    ("nimbus", "NimbusT4", "Nimbus T4"),
):
    MODELS[key] = (dict(id=key, type="stock", kind=kind, title=title, family="units",
                        tags=["танк", "техника", "foundry", "vxm2", "tank", kind],
                        description="Штатная машина Foundry. В Classic физическая форма отличается.",
                        variants=["default"], scales=[1]), None)


def _merge(boxes, axis):
    groups = {}
    for box in boxes:
        key = tuple(v for i, v in enumerate(box) if i not in (axis, axis+3))
        row = groups.setdefault(key, [])
        if row and row[-1][axis+3] == box[axis]:
            row[-1][axis+3] = box[axis+3]
        else:
            row.append(box)
    return [b for row in groups.values() for b in row]


def _foundry(kind):
    # Refresh even inside a long-lived editor when the physical source changes.
    return _decode_foundry(kind, (FOUNDRY / kind / "body.json").read_bytes())


@lru_cache(maxsize=4)
def _decode_foundry(kind, raw):
    """Join X runs of identical role and finish, then adjacent rows and slabs."""
    if __package__:
        from .foundry_fleet import validate_body_json
    else:
        from foundry_fleet import validate_body_json
    body = json.loads(raw)
    validate_body_json(body, expected_kind=kind)
    if len(body["frames"]) != 1 or body["mm"] != 200:
        raise ValueError(f"{kind}: expected a single 200 mm frame, review the template")
    frame = body["frames"][0]
    nx, ny, nz = frame["size"]
    cells = bytes.fromhex(frame["cells"])
    spans = []
    for z in range(nz):
        for y in range(ny):
            start, x = nx*(y+ny*z), 0
            for code, run in groupby(cells[start:start+nx]):
                end = x + sum(1 for _ in run)
                if code:
                    spans.append([x, y, z, end, y+1, z+1, code])
                x = end
    roles = (None, "Armour", "Core", "Engine", "Weapon", "Sensor")
    finishes = (None, "Plate", "Gun", "Optic", "Rubber", "Core", "Steel", "Energy", "Ivory")
    parts = []
    for box in _merge(_merge(spans, 1), 2):
        code = box[6]
        if not 0 < code >> 4 < len(finishes) or not 0 < code & 15 < len(roles):
            raise ValueError(f"{kind}: unexpected Foundry code {code}, review preview materials")
        parts.append(dict(min=[2*n for n in box[:3]], max=[2*n for n in box[3:6]],
                          role=roles[code & 15], material=finishes[code >> 4]))
    return dict(size=[2*nx, 2*ny, 2*nz], parts=parts, step=[2*nx, 2*nz],
                kind=kind, body_sha256=sha256(raw).hexdigest())
