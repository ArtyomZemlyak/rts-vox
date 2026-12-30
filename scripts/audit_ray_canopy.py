"""CPU audit of ray mask sampling. Uses source WKM3 and calibrated mip 3. No game or GPU."""
import argparse
from collections import Counter
from pathlib import Path
import struct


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
            yield [tuple(x[6:8] for x in rows[i:i+3]) for i in range(0, n, 3)]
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
        fan = [uv(centre+u, v) for u, v in ((.320, .744), (-.290, .709), (.348, .674), (-.283, .744))]
        for i in range(4):
            yield uv(centre, .175), fan[i], fan[(i+1) % 4]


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


def compare(title, triangles, pixels):
    grids = [list(taps(side)) for side in (8, 16, 65)]
    errors = [[0., 0., 0.] for _ in range(2)]
    delta = []
    sparse = [0., 0.]
    low = 0
    binary_error = 0.
    for tri in triangles:
        old, fine, ref = [estimate(tri, pixels, grid) for grid in grids]
        for result, (coverage, rgb) in zip(errors, (old, fine)):
            result[0] += abs(coverage-ref[0])
            result[1] += sum(abs(a-b) for a, b in zip(rgb, ref[1]))/3
            result[2] += sum(abs(coverage*a-ref[0]*b) for a, b in zip(rgb, ref[1]))/3
        delta.append(abs(old[0]-fine[0]))
        # A cyclic allocator puts one extra bit in each of the first
        # remainder phases. Report the mean error over all four variants.
        whole, rem = divmod(round(fine[0]*256), 4)
        binary_error += sum(abs((whole+(k < rem))/64-ref[0]) for k in range(4))/4
        if ref[0] < .25:
            low += 1
            for k, (fraction, rgb) in enumerate((old, fine)):
                sparse[k] += sum(abs(fraction*x-ref[0]*y) for x, y in zip(rgb, ref[1]))/3
    print(title, len(triangles), "charts. MAE coverage, linear RGB, coverage*RGB")
    for name, row in zip(("64", "256"), errors):
        print(name, *(round(x/len(triangles), 6) for x in row))
    print("dense vs coarse, absolute coverage delta mean/max",
          round(sum(delta)/len(delta), 5), round(max(delta), 5))
    print("mean binary coverage error across phases", round(binary_error/len(triangles), 6))
    print("charts <25% coverage", low, "coverage*RGB", *(round(x/max(low, 1), 6) for x in sparse))
    assert errors[1][0] < errors[0][0] and errors[1][2] < errors[0][2]
    assert binary_error < errors[0][0]


def phase(points):
    h = 0
    for p in points:
        for v in p:
            bits = struct.unpack("<I", struct.pack("<f", v))[0] if v else 0
            h = ((h ^ bits)*0x9e3779b1) & 0xffffffff
            h = ((h << 13) | (h >> 19)) & 0xffffffff
    h ^= h >> 16
    h = h*0x7feb352d & 0xffffffff
    h ^= h >> 15
    return h & 3


def upgraded(counts):
    # All measured coordinates are non-negative. Positive f32 bit ordering
    # agrees with their numeric order. Each vertex alpha is one.
    assert len(counts) <= 64
    budget = sum(n-1 for n in counts.values())//3
    return set(sorted(counts, key=lambda key: (-counts[key], key))[:budget])


def page(uvs, trees):
    counts = Counter()
    for tile, n in enumerate(trees):
        if n:
            for k, reps in enumerate((3, 3, 1, 1, 1, 1)):
                counts[uvs[tile*6+k]] += reps*n
    return upgraded(counts)


def audit(world):
    models = list(charts(world/"range-industrial.bin"))
    counts = [Counter(m) for m in models]
    assert max(map(len, counts)) <= 64
    old = sum(map(len, models))*64
    new = sum(64*(len(c)+3*len(upgraded(c))) for c in counts)
    print("WKM3 models, triangles, ordered UVs", len(models), old//64, sum(map(len, counts)))
    print("modeled alpha calls", old, new, f"{old/new:.2f}x")
    assert new <= old
    _, needles = atlas(world/"range-needles.rgba", 2)
    compare("Repeated WKM3 UVs", sorted(set.union(*(upgraded(c) for c in counts))), needles)
    raw, pines = atlas(world/"range-pines.rgba", 4)
    uvs = list(cards(raw))
    compare("Far page UVs", uvs, pines)
    for trees in ((4,), (3,), (2,), (4,)*8, (3,)*8):
        after = (trees[0]-1, *trees[1:])
        change = page(uvs, trees) ^ page(uvs, after)
        print("page", sum(trees), "->", sum(after), "trees, changed UV qualities", len(change))
        if trees[0] == 4:
            assert not change
    print("all 48 charts have 4 taps at >=20 full trees per page")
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
