"""Capture the native range from fixed cameras and build an offline viewer.

Run from the repository with python -B scripts/range_views.py.
Optional --before accepts <view>.png from the baseline (75 degree FOV,
same eye and aim); --battle accepts the numbered --shots images.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

if __package__:
    from .world_capture import EXE, ROOT, capture_scene, png_size
    from .world_files import publish
else:
    from world_capture import EXE, ROOT, capture_scene, png_size
    from world_files import publish

SCENE = ROOT / "data/range-proving-ground-v2.ron"
OUT = ROOT / "out/proving-ground-v2/gallery"
LOOKS = {"golden": "День", "dusk": "Закат", "overcast": "Облачно"}
# Eye, aim, orthographic height (0 for perspective), vertical FOV in degrees.
# All positions and lengths are in decimetres in the actual game world.
VIEWS = {
    "steppe": ("Западный карьер", (4090,913,3440,3430,323,4135,0,38)),
    "glade": ("Лощина и заводи", (4110,639,3710,3490,317,4180,0,42)),
    "elm": ("Песчаная выработка", (3745,501,4100,3325,345,4347,0,41)),
    "amber": ("Кромка воды", (3205,493,4580,3520,324,4290,0,36)),
    "edge3": ("Северный уступ", (3430,328,4223,3415,335,4405,0,48)),
    "marsh": ("Мелководье", (3700,342,4170,3550,321,4260,0,50)),
    "bank": ("Низкий берег", (3595,362,4100,3420,324,4320,0,40)),
    "highpass": ("Через перевал", (4510,1210,2930,3340,361,4370,0,30)),
    "live": ("Перекрёсток", (4150,570,3350,3720,309,3800,0,41)),
    "dirt": ("Вдоль дороги", (3920,344,3515,3655,305,3820,0,42)),
    "pond": ("Восточный пруд", (4810,334,3695,4988,296,3810,0,54)),
    "wet": ("Отражения", (4884,308,3726,4970,275,3821,0,52)),
    "main": ("Огневые рубежи", (5670,495,3160,5590,292,3920,0,40)),
    "ridge": ("Хребет", (5370,342,3850,5540,387,4530,0,48)),
    "cliffs": ("Дальний массив", (5385,1160,3360,5080,437,6440,0,36)),
    "above": ("Площадка сверху", (5810,880,3460,5560,277,3850,670,40)),
    "basin": ("Карта выработки", (4462,865.6,2984,3310,367,4370,850,40)),
    "crown": ("Каменные зубцы", (5354,608,4062,5733,439,4540,0,49)),
    "front": ("Стенка уступа", (5920,427,3938,5804,439,4515,0,50)),
    "top": ("Профиль хребта", (6094,965,4124,5579,320,4607,0,39)),
    "north": ("Лес у ущелья", (4810,1016,6924,3630,564,9336,0,32)),
    "skyline": ("Дальние хребты", (5940,1032,5782,8080,671,7444,0,45)),
    "delta": ("Западная долина", (4700,872,5232,2380,446,2676,0,40)),
    "mesa": ("Восточные отроги", (5080,908,3640,7735,638,2960,0,36)),
    "line": ("Горизонт за базой", (7580,505,7780,9512,336,9535,0,30)),
    "rim": ("У края долины", (746,608,801,284,349,234,0,38)),
    "fork": ("Вид к перевалу", (7874,638,8174,5942,501,6501,0,41)),
}
# Extra diagnostic cameras belong to opt-in routes. Keep the archived
# gallery roster and every previously recorded camera unchanged.
# Orthographic gameplay (1920x1080), measured with the normal HUD enabled.
# The opening pose uses the zone-1 offset (162,692,-1110), 590.256 dm
# vertical span and 83 px of screen-up compensation. Other poses inspect
# individual sectors, flanks, zoom levels and two alternative orientations.
PLAY_VIEWS = {
    "shooter": ("Стартовая камера · полигон", (5725.439,961.393,2706.433,5563.439,269.393,3816.433,590.256,40)),
    "bench": ("Три огневых рубежа", (5257.966,1333.281,2840.971,5016.707,302.716,4494.045,1150.999,40)),
    "approach": ("Вид на развязку", (6128.677,1843.168,2379.808,5733.07,153.293,5090.447,2242.973,40)),
    "westpit": ("Вода и обрыв", (3635.844,1144.615,2998.105,3444.643,327.88,4308.185,796.846,40)),
    "playhome": ("Командир и база", (1747.058,1388.281,-541.88,1468.255,197.343,1368.44,1416.615,40)),
    "playarmy": ("Масштаб юнитов", (1615.439,943.393,246.433,1453.439,251.393,1356.433,590.256,40)),
    "scouthome": ("Выход с базы", (2419.871,2249.923,-1762.079,1917.472,103.875,1680.281,2998.501,40)),
    "westpass": ("Западный хребет", (2493.425,2200.279,3621.718,2064.446,367.85,6561.02,2479.076,40)),
    "eastspur": ("Восточный отрог", (8340.898,1788.391,387.18,7991.178,294.527,2783.408,1918.332,40)),
    "shelf": ("Выходы песчаника", (9357.562,1238.059,799.299,9145.503,332.228,2252.293,944.41,40)),
    "protect": ("Подход к дальней базе", (8712.112,2099.057,6132.196,8274.79,230.989,9128.663,2538.101,40)),
    "reverse": ("Склон из тыла", (671.45,2016.292,2150.878,1297.898,318.818,857.565,2037.647,40)),
    "sidelook": ("Западная стена", (2935.593,1692.949,4165.12,946.608,228.836,4507.667,1610.171,40)),
    "backslope": ("Верхнее плато", (1645.044,2600.167,3828.405,1099.261,268.8,7568.027,3305.434,40)),
    "tour": ("Долина с игровой камеры", (5894.032,4174.332,-2033.55,4888.226,-122.074,4858.084,6560,40)),
    "full": ("Всё поле боя", (6528.235,5928.574,-5471.237,5057.397,-354.265,4606.727,9850,40)),
    "eagle": ("Карта с высоты", (4813,5050,5231,4813,275,5001,12500,42)),
}
# Perspective light and silhouette checks, separate from gameplay.
RIDGE_VIEWS = {
    "divide": ("Водораздел", (4740,1607,5093,2170,1942,13260,0,45)),
    "crown": ("Верховья", (1870,1063,6930,650,1295,10000,0,43)),
    "vale": ("Дальняя долина", (660,1040,2180,5090,945,11080,0,41)),
    "mesa": ("К уступам", (8460,925,4290,7560,677,2410,0,44)),
    "westtoe": ("Вход в каньон", (2595,1180,6810,1600,920,8400,0,46)),
    "breakout": ("Восточная гряда", (4780,1283,3770,7710,805,2180,0,46)),
    "closelook": ("За дальним плацем", (8830,1192,7320,8730,755,9690,0,38)),
    "frost": ("Снежные ложбины", (5220,1247,8000,-320,1930,14080,0,41)),
    "arena": ("Контрсвет", (8300,2000,8400,1390,1325,9180,0,39)),
}


def at_play_angle(name, centre, *, height=None):
    """Move a gameplay frame to a new target, preserving the eye displacement."""
    pose = PLAY_VIEWS[name][1]
    eye = tuple(round(float(c) + a - b, 3) for c, a, b in zip(centre, pose[:3], pose[3:6], strict=True))
    return (*eye, *centre, pose[6] if height is None else height, pose[7])


def sectors():
    """Survey the whole 1 km map at the normal pitch, with space for the HUD.

    Four rows follow the default orbit. Ten oblique return shots reach
    the furthest reverse slopes. Keep the order and coordinates independent
    of changes to the data so we can compare two terrain revisions.
    """
    from math import hypot

    def pose(x, z, offset, span):
        a,b,c = offset
        length = hypot(a,b,c)
        run = hypot(a,c)
        # Limit the rotated 16:9 window to 1280 cells minus both margins.
        sx = abs(a)*length/b + abs(c)*16/9
        sz = abs(c)*length/b + abs(a)*16/9
        limit = 1264*run/max(sx,sz)
        up = (-a*b/(length*run),run/length,-c*b/(length*run))
        focus = tuple(t-u*span*83/1080 for t,u in zip((x,495,z),up))
        dolly = 1.+1.15*(span-limit)/length
        eye = tuple(t+d*dolly for t,d in zip(focus,offset))
        return tuple(round(t,3) for t in eye+focus)+(span,40)

    shots = {}
    for j in range(4):
        for i in (range(4) if j%2==0 else reversed(range(4))):
            x = 1250+2500*i
            # Keep even a 102 m peak on the north boundary below the top
            # bar. The first three rows stay aligned with the K survey.
            z = 885+8230*j/3+(305 if j==3 else 0)
            label = f"Сектор {chr(65+i)}{j+1}"
            shots[f"p{i+1}{j+1}"] = (label,pose(x,z,(162,692,-1110),2380))

    views = {"r": ("С севера",(-162,692,1110)), "w": ("С запада",(-1110,692,-162)),
             "e": ("С востока",(1110,692,162))}
    for key in ("e22","r31","e13","r12","r32","r23","r21","w33","w22","e12"):
        name,offset = views[key[0]]
        i,j = int(key[1])-1,int(key[2])-1
        x = (i+.5)*10000/3
        z = (j+.5)*10000/3 + 290*(j-1)
        shots[key] = (f"{name} · {int(round(x/10))} м, {int(round(z/10))} м",
                      pose(x,z,offset,3030))
    return shots


SECTOR_VIEWS = sectors()

# Oblique lines of sight into both slot canyons. Four retain the normal
# gameplay pitch, the last looks down into otherwise hidden pockets.
RETURN_VIEWS = {
    "eastwash": ("Юго-восток · вдоль русла", (4963.74,2486.974,1809.288,8496.172,292.891,1394.539,3090,40)),
    "westback": ("Северо-запад · с обратной стороны", (846.663,2494.184,12274.348,1361.994,292.891,8743.372,3090,40)),
    "westface": ("Северо-запад · вдоль уступов", (3731.823,2556.652,5642.445,1457.279,292.891,8522.16,3090,40)),
    "eastlip": ("Юго-восток · с края плато", (12079.102,2539.395,2869.972,8734.508,292.891,1429.323,3090,40)),
    "mapdown": ("Схема рельефа · наклон 84°", (5000,18109.212,1978.453,5000,341.699,3845.894,15100,40)),
}

# Around 140 to 300 metres across at the standard gameplay pitch.
BENCH_VIEWS = {
    "overlook": ("Излучина у карьера", (3600.461,1258.824,2554.4,3366.41,259.052,4158.081,1100,40)),
    "quarrylip": ("Вдоль кромки воды", (3617.572,1112.621,2859.966,3426.633,297.001,4168.259,795,40)),
    "canyontoe": ("Над северным откосом", (5362.215,1292.371,6415.157,5140.885,346.938,7931.675,1010,40)),
    "meadow": ("Восточный луг", (8388.384,1193.069,5078.662,8175.536,283.863,6537.07,950,40)),
    "steps": ("Верховья теснины", (1432.8,1274.22,6883.409,1215.711,346.901,8370.872,980,40)),
    "scout": ("Тропа разведки", (8025.895,1336.499,4146.716,7763.575,215.97,5944.096,1300,40)),
    "northbowl": ("Выход из котловины", (4715.822,1594.08,4938.519,4399.789,244.115,7103.924,1680,40)),
}

# The first seven frames re-use the target of an archived ground-level
# camera. Keep the two pairs of magnifications on exactly the same ray.
CUT_VIEWS = {
    "mapford": ("Разъезд с высоты игрока", (4552,962,2160,4390,270,3270,430.887,40)),
    "maprut": ("Колея под обрывом", (6981,953,3932,6819,261,5042,430.887,40)),
    "zoomrut": ("Верхняя кромка выемки", (6981,953,3932,6819,261,5042,200.687,40)),
    "mapslip": ("Сосны у поворота", (5830,911,5436,5668,219,6546,430.887,40)),
    "mapgravel": ("Галечник у склона", (5555,958,5464,5393,266,6574,430.887,40)),
    "mapreedflat": ("Заводи над карьером", (3736,994,3128,3574,302,4238,430.887,40)),
    "zoomreedflat": ("Кромка тростника", (3736,994,3128,3574,302,4238,200.687,40)),
    "wideforest": ("Лес в глубине теснины", (3181.669,1608.568,6280.043,2908.041,439.738,8154.902,1380,40)),
    "alpglance": ("Хребет у границы неба", (6847.379,10525.247,5605.367,4983.596,2563.902,18375.732,12630,40)),
}

# Cross the northern switchback, then examine the toe from the road.
# The opening sector and final two reverse views stay common with earlier maps.
HEADLAND_VIEWS = {
    "headrise": ("Уступы над поворотом", (6693,1598,6516,6411,543,8448,1340,40)),
    "headwall": ("Северная стена и дно ложбины", (7974,1764,6640,6421,574,8560,1682,40)),
    "headplan": ("Вид сверху на места срыва", (6542,2375,8476,6427,557,8646,1835,40)),
    "headstrike": ("Вдоль слоёв породы", (7834,1447,8834,6504,560,8730,1220,40)),
    "headback": ("Обратный склон и дорога", (4750,1842,9635,6390,572,8680,1620,40)),
    "headroad": ("Взгляд с проезда", (6558,813,7232,6572,519,8300,940,40)),
    "headbend": ("Сосны у изгиба лога", (5757,1524,7628,5850,463,8472,774,40)),
    "headcleft": ("Расселина между пластами", (7246,1547,7737,6500,591,8635,685,40)),
    "headstair": ("Подножие южного уступа", (6760,915,7226,6529,469,8006,572,40)),
}

# Revisit the same pose from above and below each canopy transition.
# The path order is part of the test. The centre, ray and FOV stay fixed.
FOREST_SPANS = {
    "widefar": (1965, "Начало перехода"),
    "widepan": (1380, "138 м при приближении"),
    "widenearest": (795, "79,5 м при приближении"),
    "wideout": (1380, "138 м при отдалении"),
    "widerepeat": (1380, "138 м без движения"),
    "widetop": (2800, "Переход с высоты"),
    "widein": (1380, "Возврат к 138 м сверху"),
    "wide1190": (1190, "119 м при приближении"),
    "wide960": (960, "96 м при приближении"),
    "wide790": (795, "Возврат к 79,5 м сверху"),
    "wide640": (640, "64 м при приближении"),
    "wide520": (520, "Ближний лес"),
    "wide640b": (640, "64 м при отдалении"),
    "wide795b": (795, "79,5 м при отдалении"),
    "wide960b": (960, "96 м при отдалении"),
    "wide1190b": (1190, "119 м при отдалении"),
}
FOREST_VIEWS = {
    key: (title, (*CUT_VIEWS["wideforest"][1][:6], span, CUT_VIEWS["wideforest"][1][7]))
    for key, (span, title) in FOREST_SPANS.items()
}

# Eastern grove and high crowns. The first six poses must keep this order:
# prefetch the field, revisit both sides of the detail band, then sample
# the density of the undergrowth at three intermediate scales.
SPRUCE_VIEWS = {
    "sprucerow": ("С высоты разведки", (9331.899,2533.048,3521.14,8829.5,387,6963.5,2998.501,40)),
    "sprucefar": ("Восточная роща · 141,66 м", (9108.303,1577.938,5053.18,8829.5,387,6963.5,1416.615,40)),
    "sprucenear": ("У высокой сосны · 59 м", (8991.5,1079,5853.5,8829.5,387,6963.5,590.256,40)),
    "sprucemid": ("Кроны на склоне · 96 м", (9103.128,1555.83,5088.641,8829.5,387,6963.5,960,40)),
    "spruceback": ("После приближения · 141,66 м", (9108.303,1577.938,5053.18,8829.5,387,6963.5,1416.615,40)),
    "spruceagain": ("Возврат к сосне · 59 м", (8991.5,1079,5853.5,8829.5,387,6963.5,590.256,40)),
    "spruce12": ("Трава · 121 м", (9079.099,1453.188,5253.284,8829.5,387,6963.5,1210,40)),
    "spruce13": ("Трава · 130 м", (9091.82,1507.529,5166.12,8829.5,387,6963.5,1300,40)),
    "spruce15": ("Трава · 152,5 м", (9123.623,1643.379,4948.21,8829.5,387,6963.5,1525,40)),
}

# Orient the orthographic pond probes by reflecting the Golden and Dusk
# sun vectors in the horizontal plane. The flank views rotate by ±0.22 rad
# around the same point. Keep the start and the combat zoom as controls.
LIGHT_VIEWS = {
    "homehigh": ("Масштаб над базой · дальний", (1747.058,1388.281,-541.88,1468.255,197.343,1368.44,1998,40)),
    "homeclose": ("Контакт у техники · средний", (1615.439,943.393,246.433,1453.439,251.393,1356.433,918,40)),
    "suncatch": ("Пруд в направлении солнца · Golden", (5588.021,589.274,3542.56,4968,267,3798,264,40)),
    "sunslope": ("Взгляд круче отражённого луча", (5541.516,677.836,3561.719,4968,267,3798,264,40)),
    "sunleft": ("Влево от оси блика", (5628.821,589.274,3684.024,4968,267,3798,264,40)),
    "sunright": ("Вправо от оси блика", (5517.332,589.274,3413.41,4968,267,3798,264,40)),
    "sunlater": ("Пруд в направлении солнца · Dusk", (5721.863,543.514,2988.784,4968,267,3798,206,40)),
    "suncalm": ("Пруд в перспективе", (5231.342,403.88,3689.507,4968,267,3798,0,40)),
    "shimmer": ("Влажные островки в заводи", (4420.18,777.782,3827.485,3652,312,4188,330,40)),
    "catchroad": ("Разъезд в контровом свете", (5240.191,746.233,2949.213,4390,272,3270,386,40)),
    "poolgold": ("Открытая вода · Golden", (4405.366,811.138,3931.167,3447,313,4326,348,40)),
    "pooldusk": ("Открытая вода · Dusk", (4452.15,681.686,3247.045,3447,313,4326,348,40)),
}

# Start with the actual map extent and end at the perspective skyline.
# The shorter circuit must retain both hard slopes even when the close-up
# collection expands. Archive cameras never inherit new route membership.
ROUTES = {
    "review": ("full", "tour", "shooter", "approach", "westpit", "westpass",
               "eastspur", "shelf", "playarmy", "divide"),
    "gameplay": tuple(PLAY_VIEWS),
    "sectors": tuple(SECTOR_VIEWS),
    "ravines": tuple(RETURN_VIEWS),
    "landmarks": tuple(BENCH_VIEWS),
    "headland": ("p34", *HEADLAND_VIEWS, "protect", "r23", "full"),
    "sunlight": ("playhome", "homehigh", "homeclose", "playarmy", "maprut", "mapgravel",
                 "mapford", "mapreedflat", "zoomreedflat", "bank", "pond", "p34", "quarrylip",
                 "westpass", "wideforest", "divide", "eastspur", "suncatch", "sunslope", "sunleft",
                 "sunright", "sunlater", "suncalm", "poolgold", "pooldusk", "shimmer",
                 "catchroad", "line"),
    "cuts": tuple(CUT_VIEWS),
    "forest": tuple(FOREST_VIEWS),
    "spruce": tuple(SPRUCE_VIEWS),
    "skyline": tuple(RIDGE_VIEWS),
}

STUDY_VIEWS = {
    **VIEWS,
    **PLAY_VIEWS,
    **SECTOR_VIEWS,
    **RETURN_VIEWS,
    **BENCH_VIEWS,
    **HEADLAND_VIEWS,
    **LIGHT_VIEWS,
    **CUT_VIEWS,
    **FOREST_VIEWS,
    **SPRUCE_VIEWS,
    **RIDGE_VIEWS,
    "toe": ("У подножия", (678,316,262,415,315,591,0,44)),
    "yard": ("Проезд по базе", (2740,918,3010,1510,275,1520,0,45)),
    "mirrorbase": ("Западная база", (8470,1190,7110,8470,273,8550,0,43)),
    "path": ("Откос у дороги", (1009,381,857,318,329,422,0,33)),
    "plateau": ("Плато", (1400,654,836,1573,302,246,0,45)),
    "southwide": ("Южный обрыв", (6605,2571,1233,6249,550,-323,0,49)),
    # Low-angle views along the two road branches and a separate shore.
    "ford": ("Разъезд в низине", (4100,292,3388,4390,270,3270,0,45)),
    "rut": ("Колея к перевалу", (6545,289,5220,6819,261,5042,0,48)),
    "rutside": ("Мокрая обочина", (5526,290,6554,5230,266,6681,0,49)),
    "reedflat": ("Отмель у тростника", (3368,333,4385,3574,302,4238,0,49)),
    "gravel": ("Гравий крупно", (5451,322,6615,5393,266,6574,0,45)),
    "slip": ("Выезд из низины", (5734,325,6403,5668,219,6546,0,43)),
}
EVENTS = {
    "00-ready": "На позиции", "01-aim": "Наведение", "01-heavy": "Тяжёлые орудия",
    "02-flight": "Полёт", "03-contact": "Контакт", "04-exchange": "Обмен залпами",
    "05-dust": "Удар", "06-smoke": "Дым и воронки",
}
PAGE = "Proving-Ground-Gallery.html"


def baseline(camera):
    return (*camera[:7], 75)


def capture(exe, out, look, route, dimensions, hud=False):
    capture_scene(SCENE, exe, out, look, route, dimensions, hud=hud, zone=7)


def copy_images(src, dest, names):
    copied = []
    for name in names:
        path = src / (name + ".png")
        if path.is_file():
            dest.mkdir(parents=True, exist_ok=True)
            file = dest / path.name
            if file.resolve() != path.resolve():
                shutil.copyfile(path, file)
            copied.append(name)
    if not copied:
        raise ValueError(f"No matching captures in {src}")
    return copied


def build_viewer(out, looks, pairs, battle, previous="Исходник"):
    frames, pictures = [], []

    def photo(group, name):
        path = out / group / f"{name}.png"
        size = png_size(path)
        preview = path.with_suffix(".preview.jpg")
        if not preview.is_file() or preview.stat().st_mtime_ns < path.stat().st_mtime_ns:
            pictures.append(str(path))
        return {"image": path.relative_to(out).as_posix(), "size": size,
                "preview": preview.relative_to(out).as_posix()}

    for key, title in looks.items():
        images = [dict(id=name, title=label, camera=pose, **photo(key, name))
                  for name, (label, pose) in VIEWS.items()]
        frames.append(dict(id=key, title=title, images=images))
    if pairs:
        images = []
        for name in pairs:
            label, pose = VIEWS[name]
            before, after = photo("before", name), photo("after", name)
            if before["size"] != after["size"]:
                raise ValueError(f"Different sizes for {name}. Capture both at the same resolution.")
            images.append(dict(id=name, title=label, camera=baseline(pose), before=before, **after))
        frames.append(dict(id="compare", title="До и после", images=images, previous=previous))
    if battle:
        images = [dict(id=name, title=EVENTS[name], **photo("battle", name)) for name in battle]
        frames.append(dict(id="battle", title="Бой", images=images))
    if pictures:
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/image-preview.py"), *pictures,
                        "--max-dimension", "1440"], check=True, stdout=subprocess.DEVNULL)
    write_page(out / PAGE, frames)


def write_page(path, frames):
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    payload = json.dumps(frames, ensure_ascii=False, allow_nan=False).replace("<", "\\u003c")
    if frames and frames[0].get("atlas"):
        atlas = Path(__file__).with_name("range_atlas.html").read_text(encoding="utf-8")
        template = template.replace("</html>", atlas+"\n</html>")
    if frames and frames[0].get("model_heights"):
        scale = Path(__file__).with_name("range_scale.html").read_text(encoding="utf-8")
        template = template.replace("</html>", scale+"\n</html>")
    page = template.replace("/*GALLERY*/[]", payload)
    publish(path, page.encode())
    print(path)


def fingerprint(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def manifest(out, looks, pairs):
    # The historical reference is supplied by the user. Track it separately
    # from frames captured by the current executable. Battle stills are
    # checked against the actual movie timeline by range_review.
    def hashes(group, names):
        return {key: fingerprint(out/group/f"{key}.png") for key in names}

    return dict(cameras={k: list(v[1]) for k, v in VIEWS.items()},
                images={look: hashes(look, VIEWS) for look in looks},
                comparison={k: dict(before=fingerprint(out/"before"/f"{k}.png"),
                                    after=fingerprint(out/"after"/f"{k}.png"),
                                    camera=list(baseline(VIEWS[k][1]))) for k in pairs})


def record_reference(out, scene, exe, zone, names, title, *, resume=False):
    """Single camera per launch also works on the archived seven-coordinate renderer."""
    names = list(names)
    checkpoint = out / "baseline.partial.json"
    final = out / "baseline.json"
    if not title or not names or len(set(names)) != len(names):
        raise ValueError("Record a named reference with distinct cameras")
    if final.exists() or (not resume and any(out.iterdir())):
        raise ValueError("Use an empty directory or resume an interrupted reference")

    def inputs():
        return {"scene": fingerprint(scene), "exe": fingerprint(exe)}

    plan = dict(inputs=inputs(), title=title, look="golden", zone=zone,
                route={k: list(baseline(VIEWS[k][1])) for k in names})
    images = {}

    def save():
        publish(checkpoint, (json.dumps(dict(plan=plan, images=images),
                                       indent=2, ensure_ascii=False)+"\n").encode())

    if resume:
        data = json.loads(checkpoint.read_bytes())
        images = data["images"]
        # --exclude may drop a pending camera incompatible with the earlier
        # renderer. The camera, order and hash of every completed pair stay fixed.
        previous = data["plan"]
        previous["route"] = {k: v for k, v in previous["route"].items() if k in names}
        if (previous != plan or list(previous["route"]) != names
                or list(images) != names[:len(images)]
                or {p.stem for p in out.glob("*.png")} != set(images)):
            raise ValueError("Archive inputs, cameras or completed frames changed")
        check_reference(dict(plan, images=images), out, images)
        for key in images:
            if png_size(out/f"{key}.png") != (1920, 1080):
                raise ValueError(f"Bad size in saved reference: {key}")
        # Keep the error log even if the retry fails for a different reason.
        log = out / "capture.log"
        if log.exists():
            for n in range(1, 10000):
                saved = out / f"interrupted-{n}.log"
                if not saved.exists():
                    log.rename(saved)
                    break
            else:
                raise ValueError("Archive has too many interrupted logs")
    save()
    for name in names[len(images):]:
        pose = baseline(VIEWS[name][1])
        print(name, flush=True)
        capture_scene(scene, exe, out, "golden", {name: pose[:7]}, "1920,1080", hud=True, zone=zone)
        (out/"capture.log").replace(out/f"{name}.log")
        if plan["inputs"] != inputs():
            raise ValueError("Archive changed during capture")
        images[name] = dict(camera=list(pose), sha256=fingerprint(out/f"{name}.png"))
        save()
    if plan["inputs"] != inputs():
        raise ValueError("Archive changed during capture")
    report = dict(inputs=plan["inputs"], title=title, look="golden", zone=zone, images=images)
    check_reference(report, out, names)
    publish(final, (json.dumps(report, indent=2, ensure_ascii=False)+"\n").encode())
    checkpoint.unlink()


def check_reference(info, folder, keys):
    if (info["look"] != "golden" or not info["title"]
            or set(info["images"]) != set(keys) or set(info["inputs"]) != {"scene", "exe"}):
        raise ValueError("Baseline inputs are incomplete or different")
    for key in keys:
        expected = dict(camera=list(baseline(VIEWS[key][1])), sha256=fingerprint(folder/f"{key}.png"))
        if info["images"][key] != expected:
            raise ValueError(f"{key}: the reference image or the camera changed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUT)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--looks", nargs="+", choices=LOOKS, default=list(LOOKS))
    parser.add_argument("--dimensions", default="1920,1080")
    parser.add_argument("--before", type=Path, help="Original PNGs with the same eye/aim and 75° FOV")
    parser.add_argument("--record-reference", type=Path, help="Record a complete earlier .ron using --exe")
    parser.add_argument("--resume-reference", action="store_true", help="Validate and resume a partial --record-reference")
    parser.add_argument("--reference-title", default="Исходник")
    parser.add_argument("--reference-zone", type=int, default=1)
    parser.add_argument("--exclude", nargs="+", choices=VIEWS, default=[])
    parser.add_argument("--battle", type=Path, help="Folder of captures with numbered battle labels")
    parser.add_argument("--gallery-only", action="store_true", help="Rebuild the page from existing files")
    args = parser.parse_args()
    looks = {key: LOOKS[key] for key in args.looks}
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.record_reference:
        if args.before or args.battle or args.gallery_only or args.dimensions != "1920,1080":
            parser.error("Record the earlier version separately, at 1920,1080")
        record_reference(out, args.record_reference.resolve(strict=True), args.exe.resolve(strict=True),
                         args.reference_zone, [k for k in VIEWS if k not in args.exclude],
                         args.reference_title, resume=args.resume_reference)
        return
    if args.exclude or args.resume_reference:
        parser.error("--exclude and --resume-reference only apply to --record-reference")
    if args.before and (args.before/"baseline.partial.json").exists():
        parser.error("Incomplete baseline. Resume recording before using --before.")
    reference = None
    if args.before and (args.before/"baseline.json").is_file():
        reference = json.loads((args.before/"baseline.json").read_bytes())
        check_reference(reference, args.before, [k for k in VIEWS if (args.before/f"{k}.png").is_file()])
    pairs = copy_images(args.before, out / "before", VIEWS) if args.before else []
    battle = copy_images(args.battle, out / "battle", EVENTS) if args.battle else []
    if not args.gallery_only:
        exe = args.exe.resolve(strict=True)
        info = {p.name: fingerprint(p) for p in (exe, SCENE)}
        for key in looks:
            capture(exe, out/key, key, {n: v[1] for n, v in VIEWS.items()}, args.dimensions)
        if pairs:
            capture(exe, out/"after", "golden",
                    {n: baseline(VIEWS[n][1]) for n in pairs}, args.dimensions, hud=True)
        if info != {p.name: fingerprint(p) for p in (exe, SCENE)}:
            raise ValueError("Binary or scenario changed during capture")
        info.update(manifest(out, looks, pairs), reference=reference)
        publish(out / "build.json", (json.dumps(info, indent=2) + "\n").encode())
    build_viewer(out, looks, pairs, battle, reference["title"] if reference else "Исходник")


if __name__ == "__main__":
    main()
