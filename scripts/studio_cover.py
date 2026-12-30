"""Author physical, asymmetric cover on an existing packed Voxel Studio field.

Coordinates, section heights and half-open reserve rectangles are in dm.
Reads canonical compact RangeLayout records and replaces only heightfield.
Unsupported forms fail closed. Read the result with the native layout checker.
"""
import argparse
import json
from pathlib import Path
import re

import numpy as np

if __package__:
    from . import studio_map
else:
    import studio_map


FIELD = re.compile(
    r'heightfield\s*:\s*Some\s*\(\s*\(\s*'
    r'origin\s*:\s*\(\s*(\d+)\s*,\s*(\d+)\s*\)\s*,\s*'
    r'cell\s*:\s*(\d+)\s*,\s*size\s*:\s*\(\s*(\d+)\s*,\s*(\d+)\s*\)\s*,\s*'
    r'packed\s*:\s*"([0-9a-fA-F]+)"\s*,?\s*'
    r'(?:relief\s*:\s*\[([^\]]*)\]\s*,?\s*)?\)\s*\)')
PATCH = re.compile(r'\(origin:\((\d+),(\d+)\),size:\((\d+),(\d+)\),cell:(\d+),'
                   r'offsets:"([0-9a-fA-F]+)",?\),?')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def field_of(scene):
    matches = list(FIELD.finditer(scene))
    require(len(matches) == 1, 'expected one packed field (origin, cell, size, packed, [relief])')
    match = matches[0]
    x, z, c, w, h = map(int, match.groups()[:5])
    require(2 <= c <= 64 and 0 < w*h <= 2_000_000 and len(match[6]) == 4*w*h,
            'invalid base dimensions')
    residual = re.sub(r'\s+', '', match[7] or '')
    require(not PATCH.sub('', residual), 'unknown relief format')
    rows = []
    for a, b, nx, nz, cell, offsets in PATCH.findall(residual):
        rows.append(dict(origin=[int(a), int(b)], size=[int(nx), int(nz)],
                         cell=int(cell), offsets=offsets))
    return dict(origin=[x, z], cell=c, size=[w, h], packed=match[6], relief=rows), match.span()


def bounds(row):
    x, z = row['origin']
    w, h = row['size']
    c = row['cell']
    return x, z, x+(w-1)*c, z+(h-1)*c


def overlaps(a, b):
    return all(a[i] < b[i+2] and b[i] < a[i+2] for i in (0, 1))


def serialize(field):
    x, z = field['origin']
    w, h = field['size']
    c = field['cell']
    lines = ['heightfield:Some((', f'        origin:({x},{z}), cell:{c}, size:({w},{h}),',
             f'        packed:"{field["packed"]}",', '        relief:[']
    for row in field['relief']:
        a, b = row['origin']
        u, v = row['size']
        lines.append(f'            (origin:({a},{b}),size:({u},{v}),cell:{row["cell"]},'
                     f'offsets:"{row["offsets"]}"),')
    return '\n'.join([*lines, '        ],', '    ))'])


def active_rectangles(field, level, *, detail_only=False):
    """Support of nonzero interpolation weights. Row runs keep the audit small."""
    masks = []
    if not detail_only:
        heights, mats = studio_map.grid(field)
        x, z = field['origin']
        c = field['cell']
        masks.append((x+c//2, z+c//2, c, (heights != level) | (mats != 0)))
    for patch in field.get('relief', []):
        nx, nz = patch['size']
        vals = np.frombuffer(bytes.fromhex(patch['offsets']), np.int8).reshape(nz, nx)
        masks.append((*patch['origin'], patch['cell'], vals != 0))
    for ox, oz, step, mask in masks:
        changes = np.diff(np.pad(mask.astype(np.int8), ((0, 0), (1, 1))), axis=1)
        for (j, i), (_, end) in zip(np.argwhere(changes == 1), np.argwhere(changes == -1)):
            yield (ox+(int(i)-1)*step+1, oz+(int(j)-1)*step+1,
                   ox+int(end)*step, oz+(int(j)+1)*step)


def section(grid, spec):
    """Sweep a broken crest with a dip slope, ledge, scarp and talus toe.

    The controls are [station, low_edge, crest, high_edge, rise]. Independent
    crest/edge trajectories produce tilted spurs. The upper envelope joins
    intersecting beds without summing their heights at the intersection.
    """
    axis = spec['axis']
    require(axis in ('x', 'z'), 'axis must be x or z')
    stations, low, crest, high, rise = np.asarray(spec['sections']).T
    require(len(stations) >= 3 and np.all(np.diff(stations) > 0) and
            np.all(low < crest) and np.all(crest < high) and
            rise[0] == rise[-1] == 0 and np.all((0 <= rise) & (rise <= 127)),
            'bad cross sections or rise outside signed relief')
    along, across = grid if axis == 'x' else grid[::-1]
    left, mid, right, peak = (np.interp(along, stations, v) for v in (low, crest, high, rise))
    d = (across-mid) / np.where(across < mid, mid-left, right-mid)
    if spec.get('reverse', False):
        d = -d
    return peak * np.interp(d, [-1, -.69, -.51, -.28, -.13, 0, .19, .54, .74, 1],
                             [0, .24, .29, .68, .73, 1, .93, .31, .12, 0])


def make_patch(spec, coarse):
    c = spec['cell']
    require(type(c) is int and c in (1, 2, 4, 8) and c < coarse, 'invalid relief pitch')
    points = []
    for bed in spec['beds']:
        for a, lo, _, hi, _ in bed['sections']:
            points.extend([(a, lo), (a, hi)] if bed['axis'] == 'x' else [(lo, a), (hi, a)])
    require(points and all(type(v) is int and v >= 0 for p in points for v in p),
            'sections need integer map coordinates')
    xs, zs = zip(*points)
    ox, oz = min(xs)//c*c, min(zs)//c*c
    w, h = ((max(v)-o+c-1)//c+1 for o, v in ((ox, xs), (oz, zs)))
    require(min(w, h) >= 3 and w*h <= 2_000_000, 'invalid relief dimensions')
    grid = np.meshgrid(ox+c*np.arange(w), oz+c*np.arange(h))
    height = np.zeros((h, w))
    for bed in spec['beds']:
        np.maximum(height, section(grid, bed), out=height)
    offsets = np.floor(height+.5).astype(np.int8)
    require(offsets.any() and not offsets[[0, -1]].any() and not offsets[:, [0, -1]].any(),
            'empty relief or non-zero seam')
    return dict(origin=[ox, oz], size=[w, h], cell=c, offsets=offsets.tobytes().hex())


def extend(field, patches, level, size):
    """Only extend a neutral boundary, preserving every old cell centre."""
    c = field['cell']
    x, z = field['origin']
    w, h = field['size']
    boxes = list(map(bounds, patches))
    for i, b in enumerate(boxes):
        require(0 <= b[0] < b[2] < size[0] and 0 <= b[1] < b[3] < size[2]
                and not any(overlaps(b, other) for other in boxes[:i]), 'outside or overlapping relief')
    left = max(0, (x-min(b[0] for b in boxes)+c-1)//c)
    top = max(0, (z-min(b[1] for b in boxes)+c-1)//c)
    right = max(0, (max(b[2] for b in boxes)-x)//c+1-w)
    bottom = max(0, (max(b[3] for b in boxes)-z)//c+1-h)
    old = np.frombuffer(bytes.fromhex(field['packed']), '>u2').reshape(h, w)
    for delta, edge in zip((left, top, right, bottom), (old[:, 0], old[0], old[:, -1], old[-1])):
        require(not delta or np.all(edge == level*16), 'cannot extend non-neutral boundary')
    require(x >= left*c and z >= top*c and (w+left+right)*(h+top+bottom) <= 2_000_000
            and 0 < level <= 4095, 'cannot safely extend field')
    larger = np.pad(old, ((top, bottom), (left, right)), constant_values=level*16)
    return dict(origin=[x-left*c, z-top*c], size=list(larger.shape[::-1]), cell=c,
                packed=larger.astype('>u2').tobytes().hex(), relief=patches)


def exclusions(data, plan):
    """Reserve full ore, mound, forest, actor and author-defined swept areas."""
    require('procedural_relief:false' in data and not re.search(
        r'(?<!\w)(roads|rails|ridges|peaks|zones|canyons|necks|canyon_ramps|ramps|course|strata|'
        r'lab_devices|shields|initial_debris):'
        r'(?!\[\]|None)', data), 'requires a dry authored field without roads or competing features')
    require('forest_regions:Some([' in data, 'requires explicit forest regions, including Some([])')
    boxes = re.findall(r'\bmin:\((\d+),(?:\d+,)?(\d+)\),max:\((\d+),(?:\d+,)?(\d+)\)', data)
    require(len(boxes) == len(re.findall(r'\bmin:\(', data)), 'unsupported object bounds')
    for box in boxes:
        yield tuple(map(int, box))
    units = re.findall(r'kind:(\w+),(?:allied:\w+,)?at:\((\d+),\d+,(\d+)\)', data)
    require(len(units) == len(re.findall(r'\bat:\(', data)), 'unsupported actor format')
    heading = re.search(r'unit_yaws:\[([\d,]*)\]', data)
    turns = list(map(int, filter(None, heading[1].split(',')))) if heading else []
    require(not turns or len(turns) == len(units), 'mismatched headings')
    for i, (k, a, b) in enumerate(units):
        require(k in plan.get('half_extents', {}), f'missing conservative XZ envelope for {k}')
        w, h = plan['half_extents'][k]
        require(min(w, h) > 0, 'invalid actor reserve')
        if turns and turns[i] % 2:
            w, h = h, w
        x, z = int(a), int(b)
        yield x-w, z-h, x+w, z+h
    for a, b in re.findall(r'(?:gun|target|root):\((\d+),\d+,(\d+)\)', data):
        x, z = int(a), int(b)
        yield x-8, z-8, x+9, z+9
    for box in plan.get('reserves', []):
        require(len(box) == 4 and box[0] < box[2] and box[1] < box[3], 'bad reserve')
        yield box


def generate(scene, plan, variant):
    field, (start, end) = field_of(scene)
    data = re.sub(r'\s+', '', re.sub(r'//.*', '', scene))
    size = tuple(map(int, re.search(r'size:\((\d+),(\d+),(\d+)\)', data).groups()))
    level = int(re.search(r'ground_level:(\d+)', data)[1])
    selected = plan['variants'][variant]
    require(1 <= len(selected) <= 8-len(field['relief']), 'relief patch budget exceeded')
    new = [make_patch(plan['outcrops'][key], field['cell']) for key in selected]
    combined = field['relief'] + new
    require(sum(len(p['offsets']) for p in combined) <= 4_000_000, 'relief sample budget exceeded')
    result = extend(field, combined, level, size)
    forbidden = [*active_rectangles(field, level), *exclusions(data, plan)]
    # Include interpolated cells between nodes on both sides of every run.
    for box in active_rectangles(dict(relief=new), level, detail_only=True):
        for reserved in forbidden:
            require(not overlaps(box, reserved), f'cover {box} touches reserve {reserved}')
    # Match Rust valid_relief's conservative ceiling over the whole stencil.
    base, _ = studio_map.grid(result)
    x, z = result['origin']
    c = result['cell']
    for patch in new:
        a, b, u, v = bounds(patch)
        ix, iz = max(0, (a-x-c//2)//c), max(0, (b-z-c//2)//c)
        touched = base[iz:(v-z-c//2)//c+2, ix:(u-x-c//2)//c+2]
        require(int(touched.max())+max(bytes.fromhex(patch['offsets'])) < size[1], 'ceiling')
    encoded = serialize(result)
    if '\r\n' in scene:
        encoded = encoded.replace('\n', '\r\n')
    return scene[:start]+encoded+scene[end:], new, size, level


def terrain(new):
    """Only changed columns, using the shared Studio mirror of native interpolation."""
    sample = studio_map.residual(dict(origin=[0, 0], relief=new))
    changed = {}
    require(sum((u-x)*(v-z) for x, z, u, v in map(bounds, new)) <= 500_000,
            'cover report limited to 500,000 local columns')
    for p in new:
        x, z, u, v = bounds(p)
        for a in range(x+1, u):
            for b in range(z+1, v):
                y = sample(a, b)
                if y:
                    changed[a, b] = y
    return changed


def intercept(delta, level, origin, target, arc=0):
    """Intersect a straight ray or quadratic height proxy with added columns.

    Split at every voxel boundary. The concave trajectory's minimum in a
    column is at an endpoint. A corner with no interval has zero thickness.
    """
    x, y, z = origin
    dx, dy, dz = (b-a for a, b in zip(origin, target))
    stops = {0., 1.}
    for length in (abs(dx), abs(dz)):
        stops.update(i/length for i in range(1, length))
    last = 0.
    prev = y
    for t in sorted(stops)[1:]:
        mid = (t+last)*.5
        key = int(x+dx*mid), int(z+dz*mid)
        h = y+dy*t+arc*t*(1-t)
        if key in delta and level+delta[key] > min(prev, h):
            return key
        last, prev = t, h
    return None


def report(new, size, level, plan):
    delta = terrain(new)
    print(f'changed_dm2={len(delta)} share={100*len(delta)/(size[0]*size[2]):.4f}% '
          f'added_dm3={sum(delta.values())} peak_dm={max(delta.values())}')
    for label, row in plan.get('lines', {}).items():
        origin, target = row
        print(label, intercept(delta, level, origin, target) or 'open')
    for group in plan.get('fans', []):
        x, y, first, last, step = group['sources']
        target = group['target']
        visible = []
        for z in range(first, last+1, step):
            arc = 0
            if 'speed' in group:
                arc = 49*((x-target[0])**2+(z-target[2])**2)/group['speed']**2
            visible.append(intercept(delta, level, (x, y, z), target, arc) is None)
        print(group['name'], f'clear_of_new_cover={sum(visible)}/{len(visible)}',
              ''.join('.' if ok else '#' for ok in visible))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('scene', type=Path)
    p.add_argument('recipe', type=Path)
    p.add_argument('variant')
    p.add_argument('output', type=Path)
    args = p.parse_args()
    plan = json.loads(args.recipe.read_bytes())
    scene = args.scene.read_bytes().decode('utf8')
    updated, new, size, level = generate(scene, plan, args.variant)
    report(new, size, level, plan)
    with args.output.open('xb') as out:
        out.write(updated.encode('utf8'))


if __name__ == '__main__':
    main()
