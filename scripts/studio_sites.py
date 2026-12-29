"""Place real catalog parts on a final heightfield. World coordinates are dm.

Inputs are read-only. Placement never levels a row of terrain implicitly.
Pass the remaining block allowance and protection mask after seeding water.
"""
import numpy as np

if __package__:
    from .studio_parts import stamp
    from .studio_land import ground_window
else:
    from studio_parts import stamp
    from studio_land import ground_window


def _check(ok, reason):
    if not ok:
        raise ValueError(reason)


def _int(value, lo, hi):
    return type(value) is int and lo <= value <= hi


# range_forest.rs::TreeSite::position(scattered=true), including unsigned wrapping.
_STEP = 28


def _mix(v):
    v = ((v ^ (v >> 16)) * 0x7feb352d) & 0xffffffff
    v = ((v ^ (v >> 15)) * 0x846ca68b) & 0xffffffff
    return v ^ (v >> 16)


def _site(i, j):
    seed = (i * 73856093 ^ j * 19349663) & 0xffffffff
    return (i*_STEP + _mix(seed ^ 0x2ccc6f21) % _STEP,
            j*_STEP + _mix(seed ^ 0x5d23d40b) % _STEP, seed)


def _grove(points, radius, strength, width, depth):
    # Visit narrow strips along each segment. A diagonal path must not walk
    # the whole field. Hash and rank in world space, independent of edit order.
    candidates = {}
    square = radius*radius
    for (a, b), (c, d) in zip(points, points[1:] or points):
        if b > d:
            a, b, c, d = c, d, a, b
        dx, dz = c-a, d-b
        length = dx*dx+dz*dz
        for j in range(max(0, b-radius)//_STEP, min(depth-1, d+radius)//_STEP+1):
            if dz:
                lo = max(0, j*_STEP-radius-b)
                hi = min(dz, (j+1)*_STEP-1+radius-b)
                left = a + min(lo*dx, hi*dx)//dz
                right = a + max(lo*dx, hi*dx)//dz
            else:
                left, right = min(a, c), max(a, c)
            for i in range(max(0, left-radius)//_STEP, min(width-1, right+radius)//_STEP+1):
                x, z, seed = _site(i, j)
                if x >= width or z >= depth or _mix(seed ^ 0x413c5081) % 100 >= strength:
                    continue
                px, pz = x-a, z-b
                dot = px*dx+pz*dz
                dist = (px*px+pz*pz if dot <= 0 else (x-c)**2+(z-d)**2 if dot >= length
                        else (px*dz-pz*dx)**2/length)
                if dist <= square:
                    candidates[j, i] = (_mix(seed ^ 0x6acd384b), j, i, x, z, seed)
    if not candidates:
        x, z = points[0]
        yield x, z, _site(x//_STEP, z//_STEP)[2]
    for _, _, _, x, z, seed in sorted(candidates.values(), reverse=True):
        yield x, z, seed


class _Unsuitable(ValueError):
    """A single site may fail without invalidating other forest candidates."""


class _Occupied:
    """Index disjoint half-open footprints. Adjacent walls may share a face."""

    def __init__(self):
        self.buckets = {}

    @staticmethod
    def keys(left, top, right, bottom):
        for j in range(top//64, (bottom-1)//64+1):
            for i in range(left//64, (right-1)//64+1):
                yield i, j

    def blocked(self, l, t, r, b, gap):
        for key in self.keys(l-gap, t-gap, r+gap, b+gap):
            for x, z, u, w in self.buckets.get(key, ()):
                if x < r+gap and l-gap < u and z < b+gap and t-gap < w:
                    return True
        return False

    def add(self, rect):
        for key in self.keys(*rect):
            self.buckets.setdefault(key, []).append(rect)


def _grade(h, cell, area, interpolated, offset, rows, family, scale):
    # Only feet carry the load. A deck, canopy or lintel may span a hollow.
    # Check every dm under them too, to reject a hillside through the model.
    l, t, r, b = area
    if interpolated:
        ground = ground_window(h, cell, l, t, r, b, offset=offset)
    else:
        ground = h[np.arange(t, b)[:, None]//cell, np.arange(l, r)[None, :]//cell]
    low, high = {}, {}
    for i, (x, y, z, u, v, w, mat, _) in enumerate(rows):
        if not mat:
            continue
        sample = ground[z-t:w-t, x-l:u-l]
        high[i] = int(sample.max())
        if y <= 0:
            low[i] = int(sample.min())
    _check(low, "У детали нет опоры.")
    level = min(low.values())
    # Slab tops at grade must stay exposed. Rigid foundations tolerate one
    # decimetre of embedment. Rocks and roots can key into two dm per scale.
    tolerance = 2*scale if family in ("rock", "tree", "plant") else 1
    for i, peak in high.items():
        y, v = rows[i][1], rows[i][4]
        limit = 0 if v <= 0 else min(tolerance, v-1) if y <= 0 else y
        if peak > level+limit:
            raise _Unsuitable("Перепад высот под опорами. Сначала выровняйте площадку.")
    return level


def apply(heights, materials, protected, project, commands, *, offset=None):
    """Ordered [x,y,z,u,v,w,material,owner,zero-based command index] rows.

    Commands and result boxes are in world space. offset(x,z) works in local
    heightfield coordinates, exactly like studio_land.apply.
    """
    cell, models, budget = project["cell"], project["models"], project["blockBudget"]
    ox, oz = project["origin"]
    width, ceiling, depth = project["size"]
    nz, nx = heights.shape
    interp = project.get("interpolated", True)
    _check(_int(cell, 2, 64) and _int(budget, 0, 2**53-1) and type(interp) is bool
           and materials.shape == protected.shape == heights.shape
           and (nz, nx) == (project.get("rows", nz), project.get("cols", nx)),
           "Неверные слои, шаг сетки или лимит блоков.")
    occupied, result = _Occupied(), []

    def put(asset, x, z, yaw, scale, index, growth=100, gap=0):
        rows = stamp(asset, x-ox, z-oz, 0, yaw, scale)
        if growth != 100:
            # Every boundary, including the crown/stem joint, rounds identically.
            for row in rows:
                for k in (1, 4):
                    row[k] = (row[k]*growth+50)//100
            if any(row[1] >= row[4] for row in rows):
                rows = stamp(asset, x-ox, z-oz, 0, yaw, scale)
        l, t = min(a[0] for a in rows), min(a[2] for a in rows)
        r, b = max(a[3] for a in rows), max(a[5] for a in rows)
        if l < 0 or t < 0 or r > nx*cell or b > nz*cell or r+ox > width or b+oz > depth:
            raise _Unsuitable("Габарит выходит за границы поля.")
        if protected[t//cell:(b-1)//cell+1, l//cell:(r-1)//cell+1].any():
            raise _Unsuitable("Здесь вода или защищённая территория.")
        if occupied.blocked(l, t, r, b, gap):
            raise _Unsuitable("Место занято другой деталью.")
        level = _grade(heights, cell, (l, t, r, b), interp, offset, rows, asset["family"], scale)
        if level < 1 or any(level+a[1] < 0 or level+a[4] > ceiling for a in rows):
            raise _Unsuitable("Деталь выходит за границы высоты карты.")
        _check(len(result)+len(rows) <= budget,
               "Недостаточно свободных блоков. Уменьшите плотность или число объектов.")
        occupied.add((l, t, r, b))
        for a, y, c, u, v, w, mat, owner in rows:
            result.append([a+ox, y+level, c+oz, u+ox, v+level, w+oz, mat, owner, index])

    for index, cmd in enumerate(commands):
        kind = cmd.get("kind")
        if kind not in ("place", "forest"):
            continue
        try:
            key = cmd.get("model")
            _check(isinstance(key, str) and key in models, "Неизвестная модель.")
            asset = models[key]
            if kind == "place":
                _check(_int(cmd.get("x"), 0, width-1) and _int(cmd.get("z"), 0, depth-1)
                       and _int(cmd.get("scale"), 1, 3) and _int(cmd.get("yaw"), 0, 3),
                       "Проверьте координаты, размер и поворот.")
                put(asset, cmd["x"], cmd["z"], cmd["yaw"], cmd["scale"], index)
                continue
            _check(asset["family"] == "tree", "Для леса выберите дерево.")
            points, radius, strength = cmd.get("points"), cmd.get("radius"), cmd.get("strength")
            _check(_int(radius, 1, 2**31-1) and _int(strength, 1, 100) and isinstance(points, list)
                   and points and all(isinstance(p, list) and len(p) == 2 and _int(p[0], 0, width-1)
                                      and _int(p[1], 0, depth-1) for p in points),
                   "Проверьте радиус, плотность и точки леса.")
            gap = 2+(100-strength)*max(asset["size"][::2])//100
            start = len(result)
            reason = ""
            for x, z, seed in _grove(points, radius, strength, width, depth):
                try:
                    put(asset, x, z, seed % 4, 1, index, 88+_mix(seed ^ 0x63d83595) % 25, gap)
                except _Unsuitable as error:
                    reason = str(error)
            _check(len(result) > start, "Нет места для деревьев. "+reason)
        except ValueError as error:
            raise ValueError(f"Действие №{index+1}. {error}") from error
    return result
