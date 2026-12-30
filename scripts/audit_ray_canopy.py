"""CPU audit of ray mask sampling. Uses source WKM3 and calibrated mip 3. No game or GPU."""
import argparse
from collections import Counter
from pathlib import Path
import struct
from itertools import permutations


def charts(file):
    src = file.read_bytes()
    assert src[:4] == b"WKM3"
    p = 4
    while p < len(src):
        size, = struct.unpack_from("<H", src, p)
        name = src[p+2:p+2+size].decode()
        p += 2 + size
        n, = struct.unpack_from("<I", src, p + 10)
        p += 14
        end = p + n*36
        if name.startswith(("pine", "range_fir", "range_veteran")) and not name.endswith(("_stump", "_limbs", "_trunk")):
            rows = list(struct.iter_unpack("<8fI", src[p:end]))
            seen = set()
            for i in range(0, n, 3):
                a, b, c = sorted(x[:3] for x in rows[i:i+3])
                assert (a, b, c) not in seen
                seen.add((a, b, c))
                x, y, z = [v-u for u,v in zip(a,b)]
                r, s, t = [v-u for u,v in zip(a,c)]
                assert any((y*t-z*s, z*r-x*t, x*s-y*r))
            assert all(min(row[6:8]) >= 0 for row in rows)
            yield [tuple(sorted(x[6:8] for x in rows[i:i+3])) for i in range(0, n, 3)]
        p = end
    assert p == len(src)


def atlas(file, columns):
    """Mirror card_mips::calibrate at 128px. No spatial filtering in the ray sampler."""
    src = file.read_bytes()
    raw = src[3:4*1024**2:4]
    mip = src[4*(1024**2 + 512**2 + 256**2):][:128*128*4]
    alpha = mip[3::4]

    def chart(x, y, side):
        return x * columns // side + (y * 2 // side) * columns

    target = Counter(chart(i % 1024, i // 1024, 1024) for i, a in enumerate(raw) if a >= 108)
    hist = [Counter() for _ in range(columns*2)]
    for y in range(256):
        for x in range(256):
            # Bilinear samples at offsets -1/4 and 1/4, wrap at the atlas edge.
            def pair(row):
                pix = row % 128 * 128
                return 3 * alpha[pix + x//2] + alpha[pix + (x//2 + 2*(x % 2)-1) % 128]
            value = (3*pair(y//2) + pair(y//2 + 2*(y % 2)-1) + 8)//16
            hist[chart(x, y, 256)][value] += 1
    scales = []
    for i, bins in enumerate(hist):
        rank = int(0.5 + (256**2 // len(hist) - 1)*target[i]/(1024**2 // len(hist)))
        total = 0
        scale = 1.
        for v in range(255, 0, -1):
            total += bins[v]
            if total > rank:
                scale = min(1.60, max(.72, .42*255/v))
                break
        scales.append(scale)

    def linear(v):
        s = v / 255.
        return s/12.92 if s <= 0.04045 else ((s+.055)/1.055)**2.4

    pixels = []
    for i, (r, g, b, a) in enumerate(struct.iter_unpack("4B", mip)):
        if int(a*scales[chart(i % 128, i//128, 128)] + .5) >= 108:
            pixels.append((linear(r), linear(g), linear(b)))
        else:
            pixels.append(None)
    return raw, pixels


def whorl_band(raw, tile):
    # Same 32 x 56 grid and zero-based ranks as range_woods/whorl.rs.
    samples = []
    for j in range(56):
        begin = (tile//4*512+8*j+4)*1024 + tile%4*256
        samples.extend((j, i) for i in range(32) if raw[begin+8*i+4] >= 108)
    if len(samples) < 16:
        return None
    top = samples[len(samples)//4][0]
    edge = samples[3*len(samples)//4][0]
    if edge - top < 8:
        return None
    xs = [i for j, i in samples if j == top]
    return (top+.5)/64, (sum(xs)/len(xs)+.5)/32, (edge+.5)/64


def cards(raw):
    for tile in range(8):
        def row(y):
            i = (tile//4*512+y)*1024 + tile%4*256
            return raw[i:i+256]
        last = next(y for y in range(511, -1, -1) if max(row(y)) > 106)
        xs = [x for y in range(last-12, last+1) for x, a in enumerate(row(y)) if a > 106]
        centre = ((sum(xs)/len(xs)+.5)/256 - .008)/.984
        bottom = (last+.5)/512

        def uv(u, v):
            return ((tile % 4 + .008 + u*.984)/4, (tile//4 + .004 + v*(bottom-.004))/2)

        a, b, c, d = uv(0, 1), uv(1, 1), uv(1, 0), uv(0, 0)
        yield a, b, c
        yield a, c, d
        band = whorl_band(raw, tile)
        peak, origin, scale, shift = uv(centre, .175), centre, 1., 0.
        if band is not None:
            top, axis, edge = band
            open_bole = max(0., min(1., (.51-.5*(top+edge))/.12))
            peak = uv(.25+.5*axis, top-.12*(1.-open_bole))
            origin, scale, shift = .5, 1.08-.28*open_bole, edge-.72
        tips = ((.320, .744), (-.290, .709), (.348, .674), (-.283, .744))
        fan = [uv(origin+u*scale, v+shift) for u, v in tips]
        for i in range(4):
            yield peak, fan[i], fan[(i+1) % 4]


def taps(side):
    for y in range(side):
        for i in range(2*(side-y) - 1):
            d = 1 + i % 2
            u, v = (3*(i//2)+d)/(3*side), (3*y+d)/(3*side)
            yield 1.-u-v, u, v


def estimate(triangle, pixels, grid):
    (ax, ay), (bx, by), (cx, cy) = triangle
    r = g = b = n = 0
    for w, u, v in grid:
        x = min(127, max(0, int(128*(w*ax + u*bx + v*cx))))
        y = min(127, max(0, int(128*(w*ay + u*by + v*cy))))
        rgb = pixels[y*128+x]
        if rgb:
            n += 1
            r += rgb[0]
            g += rgb[1]
            b += rgb[2]
    return n/len(grid), (r/max(n, 1), g/max(n, 1), b/max(n, 1))


def chart_key(triangle):
    return sorted((bits(x), bits(y), bits(1.)) for x, y in triangle)


def choose(low, covered, seed):
    if covered == 4:
        return low, 15
    chosen = 0
    start = mix(seed) & 3
    for _ in range(covered):
        eligible = low & ~chosen
        assert eligible
        flag = next(1 << ((start+j) & 3) for j in range(4) if eligible & (1 << ((start+j) & 3)))
        chosen |= flag
        low = (low & ~flag) or 15
    assert chosen.bit_count() == covered
    return low, chosen


def cells():
    for y in range(8):
        for i in range(15-2*y):
            d = 1 + i % 2
            u, v = 3*(i//2)+d, 3*y+d
            yield 24-u-v, u, v


def variant_means(triangle, pixels):
    seed = hash_words(chart_key(triangle))
    low = 15
    totals = [[0., 0., 0.] for _ in range(4)]
    n = [0]*4
    for bit, (_, u, v) in enumerate(cells()):
        sign = 1 if u % 3 == 1 else -1
        hits = []
        for du, dv in ((0, 0), (-1, -1), (2, -1), (-1, 2)):
            x, y = 2*u + sign*du, 2*v + sign*dv
            weights = 48-x-y, x, y
            px, py = (min(127, max(0, int(128*sum(p[j]*w for p, w in zip(triangle, weights))/48))) for j in (0, 1))
            rgb = pixels[py*128+px]
            if rgb:
                hits.append(rgb)
        if not hits:
            continue
        low, selected = choose(low, len(hits), seed ^ bit)
        color = [sum(c)/len(hits) for c in zip(*hits)]
        for i in range(4):
            if selected & (1 << i):
                n[i] += 1
                for j in range(3):
                    totals[i][j] += color[j]
    assert max(n)-min(n) <= 1
    return [(k/64, tuple(x/max(k, 1) for x in rgb)) for k, rgb in zip(n, totals)]


def estimated_taps(keys):
    counts = {}
    for key in keys:
        if key is None:
            continue  # failed geometric normal before UV access
        if key in counts or len(counts) < 64:
            counts[key] = counts.get(key, 0)+1
        else:
            counts = {k: n-1 for k, n in counts.items() if n > 1}
    actual = Counter(k for k in keys if k is not None)
    assert all(0 < n <= actual[k] for k, n in counts.items())
    cost = 64*sum(n if k not in counts else 4 if counts[k] >= 4 else 1 for k, n in actual.items())
    assert cost <= 64*sum(actual.values())
    return cost


def sanity():
    assert estimated_taps([None]*7 + [1]) == 64
    assert estimated_taps([None]*64 + [1]*100) == 256
    assert estimated_taps(list(range(64)) + [64]*100) == 64*64+256
    assert estimated_taps(list(range(1024))) == 1024*64
    assert estimated_taps([1]*7 + [2]) == 320
    assert estimated_taps([1]*2) == 64
    assert estimated_taps([1]*3) == 64
    assert estimated_taps([1]*4) == 256
    print("Valid-face budgets, unique prefixes and repetition thresholds OK")
    for order in permutations(range(3)):
        for bit, bary in enumerate(cells()):
            dst = [0, 0, 0]
            for i in range(3):
                dst[order[i]] = bary[i]
            y = dst[2]//3
            mapped = y*(16-y) + 2*(dst[1]//3) + bary[1] % 3 - 1
            assert list(cells())[mapped] == tuple(dst)
    # Exhaust all nonempty low-phase sets and all possible hit counts.
    for low in range(1, 16):
        for covered in range(5):
            for seed in range(16):
                _, selected = choose(low, covered, seed)
                heights = [int(not low & (1 << j)) + int(bool(selected & (1 << j))) for j in range(4)]
                assert max(heights)-min(heights) <= 1
    low = 15
    masks = [0]*4
    seed = hash_words(chart_key(((0., 0.), (1., 0.), (0., 1.))))
    for bit in range(64):
        low, selected = choose(low, 2, seed ^ bit)
        for i in range(4):
            if selected & (1 << i):
                masks[i] |= 1 << bit
    assert len(set(masks)) == 4 and all(m.bit_count() == 32 for m in masks)
    print("6 x 64 cell permutations, 1200 balancing cases and half-hit masks OK")


def compare(title, triangles, pixels):
    grids = [list(taps(side)) for side in (8, 16, 65)]
    errors = [[0., 0., 0.] for _ in range(2)]
    delta = []
    sparse = [0., 0.]
    low = 0
    binary_error = 0.
    binary_color = 0.
    binary_premul = 0.
    flux_error = 0.
    for tri in triangles:
        old, ref = [estimate(tri, pixels, grid) for grid in (grids[0], grids[2])]
        variants = variant_means(tri, pixels)
        coverage = sum(q for q, _ in variants)/4
        flux = tuple(sum(q*c[j] for q, c in variants)/4 for j in range(3))
        fine = (coverage, tuple(x/coverage if coverage else 0. for x in flux))
        # Recompute the integrated energy directly from the 256 accepted
        # taps, without averaging per-cell or per-variant material first.
        direct = estimate(tri, pixels, grids[1])
        flux_error = max(flux_error, abs(coverage-direct[0]), *(abs(x-direct[0]*y) for x,y in zip(flux,direct[1])))
        for result, (coverage, rgb) in zip(errors, (old, fine)):
            result[0] += abs(coverage-ref[0])
            result[1] += sum(abs(a-b) for a, b in zip(rgb, ref[1]))/3
            result[2] += sum(abs(coverage*a-ref[0]*b) for a, b in zip(rgb, ref[1]))/3
        delta.append(abs(old[0]-fine[0]))
        for q, c in variants:
            binary_error += abs(q-ref[0])/4
            binary_color += sum(abs(x-y) for x,y in zip(c,ref[1]))/12
            binary_premul += sum(abs(q*x-ref[0]*y) for x,y in zip(c,ref[1]))/12
        if ref[0] < .25:
            low += 1
            for k, (fraction, rgb) in enumerate((old, fine)):
                sparse[k] += sum(abs(fraction*x-ref[0]*y) for x, y in zip(rgb, ref[1]))/3
    print(title, len(triangles), "charts. MAE coverage, linear RGB, coverage*RGB")
    for name, row in zip(("64", "256"), errors):
        print(name, *(round(x/len(triangles), 6) for x in row))
    print("dense vs coarse, absolute coverage delta mean/max",
          round(sum(delta)/len(delta), 5), round(max(delta), 5))
    print("mean binary errors across phases", *(round(x/len(triangles), 6) for x in (binary_error,binary_color,binary_premul)))
    print("max direct vs distributed coverage and RGB integral error", flux_error)
    print("charts <25% coverage", low, "coverage*RGB", *(round(x/max(low, 1), 6) for x in sparse))
    assert errors[1][0] < errors[0][0] and errors[1][2] < errors[0][2]
    assert binary_error < errors[0][0] and binary_premul < errors[0][2]
    assert flux_error < 1e-12


def bits(v):
    return struct.unpack("<I", struct.pack("<f", v))[0] if v else 0


def mix(h):
    h ^= h >> 16
    h = h*0x7feb352d & 0xffffffff
    return h ^ (h >> 15)


def hash_words(words):
    h = 0
    for row in words:
        for x in row:
            h = ((h ^ x)*0x9e3779b1) & 0xffffffff
            h = ((h << 13) | (h >> 19)) & 0xffffffff
    return mix(h)


def phase(points):
    quantized = sorted(tuple(0 if abs(v) < 1e-7 else (bits(v)+32) & ~63 for v in p) for p in points)
    return hash_words(quantized) & 3


def upgraded(counts):
    assert len(counts) <= 64
    return {k for k, n in counts.items() if n >= 4}


def page(uvs, trees):
    counts = Counter()
    for tile, n in enumerate(trees):
        if n:
            for k, reps in enumerate((3, 3, 1, 1, 1, 1)):
                counts[uvs[tile*6+k]] += reps*n
    return upgraded(counts)


def audit(world):
    sanity()
    models = list(charts(world/"range-industrial.bin"))
    counts = [Counter(m) for m in models]
    assert max(map(len, counts)) <= 64
    old = sum(map(len, models))*64
    new = sum(estimated_taps(model) for model in models)
    print("WKM3 models, triangles, canonical UVs", len(models), old//64, sum(map(len, counts)))
    print("modeled alpha calls", old, new, f"{old/new:.2f}x")
    assert new <= old
    _, needles = atlas(world/"range-needles.rgba", 2)
    compare("Repeated WKM3 UVs", sorted(set.union(*(upgraded(c) for c in counts))), needles)
    raw, pines = atlas(world/"range-pines.rgba", 4)
    uvs = [tuple(sorted(tri)) for tri in cards(raw)]
    compare("Far page UVs", uvs, pines)
    for trees in ((4,), (3,), (2,), (4,)*8, (3,)*8):
        after = (trees[0]-1, *trees[1:])
        change = page(uvs, trees) ^ page(uvs, after)
        print("page", sum(trees), "->", sum(after), "trees, changed UV qualities", len(change))
        assert all(c in uvs[:6] for c in change)
        assert len(change) == {4: 4, 3: 0, 2: 2}[trees[0]]
    print("full quality after 4 cards per island, 2 cards for upright sheets")
    phases = [phase(((0, 0, z), (1, 0, z), (0, 1, z))) for z in range(4096)]
    pairs = Counter(zip(phases, phases[1:]))
    print("Aligned sheets, bins", sorted(Counter(phases).items()), "pair min/max", min(pairs.values()), max(pairs.values()))
    assert len(pairs) == 16 and 200 < min(pairs.values()) <= max(pairs.values()) < 320
    for k in (1, 2, 3):
        measured = sum(n for (a, b), n in pairs.items() if a >= k and b >= k)/(len(phases)-1)
        reference = ((4-k)/4)**2
        print("pair transmittance", k, "of 4 samples hit", round(measured, 5), "independent", reference)
        assert abs(measured-reference) < .015


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    audit(parser.parse_args().root/"data/asset-studio/world")
