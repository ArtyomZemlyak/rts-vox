"""Bake Nautilus artwork in stock Crawler coordinates. No simulation edits."""
import argparse
import json
import math
import runpy
from pathlib import Path

try:
    import asset_studio_grid as grid
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid


NX, NY, NZ = 184, 52, 80
DIR = Path(__file__).resolve().parents[1] / 'data/asset-studio/crawler/nautilus'
(AIR, TEAM, IRON, GLASS, BLACK, AMBER, STEEL, MINT, BONE, ORANGE, BRASS,
 SMOKE, LIGHT, ALLOY, SLATE) = range(15)


def index(x, y, z):
    return x + NX * (y + NY * z)


def template(path):
    """The stock exporter emits each exposed face. Close each X run exactly."""
    body = bytearray(NX * NY * NZ)
    edges = {}
    paint = {}
    with path.open(encoding='utf-8') as stream:
        for line in stream:
            (layer, x, y, z, side), finish, *_ = json.loads(line)
            assert layer == 0
            paint[index(x, y, z)] = abs(finish)
            if side < 2:
                edges.setdefault((y, z), []).append((x, 1-side))
    for (y, z), endpoints in edges.items():
        assert len(endpoints) % 2 == 0
        points = sorted(endpoints)
        for (lo, a), (hi, b) in zip(points[::2], points[1::2]):
            assert (a, b) == (0, 1)
            for x in range(lo, hi+1):
                i = index(x, y, z)
                body[i] = paint.get(i, IRON)
    return body


class Model:
    def __init__(self):
        self.body = bytearray(NX * NY * NZ)

    def put(self, x, y, z, finish):
        assert 0 <= x < NX and 0 <= y < NY and 0 <= z < NZ
        self.body[index(x, y, z)] = finish

    def box(self, xs, ys, zs, finish):
        for z in range(*zs):
            for y in range(*ys):
                for x in range(*xs):
                    self.put(x, y, z, finish)

    def tube(self, xs, y, z, r, finish):
        for dy in range(-r, r+1):
            for dz in range(-r, r+1):
                if dy*dy + dz*dz <= r*r+1:
                    self.box(xs, (y+dy, y+dy+1), (z+dz, z+dz+1), finish)

    def drive(self, stock):
        # Keep the actual four track silhouettes and the spinning rotor.
        for z in range(NZ):
            for y in range(NY):
                for x in range(NX):
                    f = stock[index(x, y, z)]
                    if not f:
                        continue
                    if y < 14 and x < 145:
                        if z in (2, 77) and f == STEEL:
                            hub = min((x-c)**2 + (y-7)**2 for c in (48, 71, 108, 131))
                            f = IRON if hub <= 1 else ORANGE if hub <= 11 else STEEL
                        self.put(x, y, z, f)
                    if x < 150:
                        continue
                    dy, dz = y-26, z-40
                    r = math.hypot(dy, dz)
                    if r > (24.01 if x >= 156 else 7.01):
                        continue
                    phase = (math.atan2(dz, dy)*3/math.pi) % 1
                    f = SLATE if x % 5 == 0 else IRON
                    if r < 8:
                        f = LIGHT if 5 <= r < 6.4 else STEEL if r >= 6.4 else IRON
                    elif x >= 169:
                        f = ALLOY if r > 21 else SLATE
                        if .11 < phase < .47:
                            f = ORANGE if r < 20 else STEEL
                        if .61 < phase < .89:
                            f = BLACK if r < 21 else ORANGE
                    elif x in (157, 165, 168):
                        f = STEEL
                    elif x == 162:
                        f = ORANGE
                    self.put(x, y, z, f)

    def interior(self):
        b = self.box
        # Central load spine, drive block and protected core in their stock bays.
        b((25, 131), (14, 17), (8, 72), IRON)
        b((29, 123), (17, 44), (28, 52), SLATE)
        b((30, 48), (22, 34), (28, 52), BRASS)
        b((60, 76), (24, 36), (32, 48), MINT)
        for x in range(32, 119, 8):
            b((x, x+3), (18, 43), (26, 54), IRON)
        # One working gallery on either side. Mirror after the near side is built.
        b((27, 122), (28, 30), (13, 30), STEEL)
        b((30, 113), (18, 20), (15, 25), BLACK)
        for x in range(30, 111, 4):
            b((x, x+3), (20, 21), (15, 25), SLATE)
            b((x, x+2), (18, 20), (14, 16), STEEL)
        b((30, 112), (22, 23), (17, 18), ORANGE)
        for x in range(30, 112, 10):
            b((x, x+1), (17, 23), (17, 18), BRASS)
            b((x, x+3), (26, 28), (18, 22), AMBER)
            b((x, x+2), (17, 28), (24, 27), IRON)
        # Vertical cooling cells, end caps, bus bars and compressor.
        for x in (36, 43, 50, 57):
            for y in range(30, 42):
                f = STEEL if y in (30, 40) else IRON if y in (31, 39) else BRASS if y == 41 else SMOKE
                for a in range(-2, 3):
                    for c in range(-2, 3):
                        if a*a+c*c <= 5:
                            self.put(x+a, y, 20+c, LIGHT if f == SMOKE and c == -2 else f)
        b((33, 99), (42, 44), (19, 21), BRASS)
        self.tube((62, 105), 35, 21, 4, TEAM)
        for x in (62, 74, 84, 99):
            self.tube((x, x+2), 35, 21, 5, STEEL)
        for x in range(87, 100, 3):
            b((x, x+1), (31, 40), (17, 20), STEEL)
        b((63, 84), (34, 36), (17, 19), ORANGE)
        for x in (65, 77):
            b((x, x+6), (33, 38), (17, 19), BONE)
            b((x+1, x+5), (35, 36), (17, 18), TEAM)
        for x in (35, 52, 69, 86):
            b((x, x+6), (29, 30), (17, 20), ORANGE)
            b((x, x+4), (28, 29), (18, 20), AMBER)
        for x in (91, 96):
            b((x, x+2), (36, 38), (17, 19), MINT)
        b((27, 31), (17, 45), (12, 31), IRON)
        b((103, 107), (17, 44), (13, 29), IRON)

    def shell(self):
        b = self.box
        # Undercarriage, recessed radiator band and reinforced side rail.
        b((25, 131), (15, 20), (7, 12), SLATE)
        b((29, 127), (17, 25), (10, 13), TEAM)
        b((32, 103), (18, 23), (9, 11), BLACK)
        for x in range(33, 104, 3):
            b((x, x+1), (18, 23), (8, 10), STEEL if x % 4 == 0 else SLATE)
        for x in (44, 104):
            b((x, x+32), (12, 16), (4, 17), IRON)
            b((x, x+31), (14, 16), (3, 5), STEEL)
            b((x+1, x+30), (10, 15), (1, 4), IRON)
            for i in range(24):
                for y in range(11, 15):
                    self.put(x+3+i, y, 1, ORANGE if (i-y) % 8 < 4 else BLACK)
        for x in (29, 68, 98, 122):
            b((x, x+4), (15, 24), (6, 12), IRON)
            b((x, x+4), (17, 22), (5, 7), TEAM)
            b((x+1, x+3), (18, 19), (5, 6), ALLOY)
        b((75, 96), (14, 22), (6, 11), TEAM)
        b((77, 94), (15, 21), (5, 7), SLATE)
        for x in range(79, 94, 4):
            b((x, x+2), (16, 20), (5, 6), IRON)
            b((x, x+2), (19, 20), (5, 6), LIGHT)
        # Segmented ceramic carapace. Paired bevels and real inset gaps.
        for x in range(25, 127):
            rear = x < 36
            front = x >= 105
            band = (x - 37) % 17
            gap = not front and not rear and band == 0
            ridge = 2 if gap else 1 if band in (1, 16) and not front else 0
            end = max(0, 31-x, x-119)
            top = 47 - end//2 - ridge
            for y in range(23, top):
                shoulder = max(0, y-40, 29-y)
                z = 10 + (shoulder*2)//3 + end//2 + ridge
                f = BONE
                if rear or x in (116, 117):
                    f = ORANGE
                if y < 27:
                    f = TEAM
                if gap:
                    f = SLATE
                if front and 32 <= y <= 41:
                    z += 1
                    f = IRON if y in (32, 41) or x in (106, 115, 124) else SMOKE
                    if f == SMOKE and y in (34, 39):
                        f = LIGHT if y == 34 else TEAM
                b((x, x+1), (y, y+1), (z, z+3), f)
            b((x, x+1), (top-3, top), (14+end//2, 40), SLATE if gap else ORANGE if rear or x in (116, 117) else BONE)
        # Tail cap and a glazed bridge with dark corner posts.
        b((25, 29), (20, 42), (15, 40), ORANGE)
        b((24, 26), (24, 39), (21, 40), IRON)
        for y in range(25, 39, 3):
            b((23, 26), (y, y+1), (23, 40), STEEL)
        b((24, 26), (25, 27), (16, 20), LIGHT)
        b((105, 127), (19, 32), (13, 40), TEAM)
        b((106, 127), (29, 32), (11, 40), ORANGE)
        b((106, 125), (31, 43), (16, 40), IRON)
        for z in range(15, 40):
            x = 126 - max(0, 21-z)//2
            b((x-2, x+1), (31, 43), (z, z+1), IRON if z % 9 == 0 else SMOKE)
            if z % 9:
                self.put(x, 34, z, LIGHT)
                self.put(x, 39, z, TEAM)
        b((108, 128), (42, 44), (11, 40), ORANGE)
        b((119, 126), (44, 46), (17, 40), ORANGE)
        b((107, 116), (46, 48), (22, 40), TEAM)
        b((108, 115), (47, 49), (23, 40), SLATE)
        b((109, 114), (48, 49), (25, 39), IRON)
        for z in range(26, 39, 3):
            b((109, 114), (48, 49), (z, z+1), STEEL)
        b((115, 121), (45, 47), (15, 22), ORANGE)
        b((116, 120), (46, 47), (16, 20), ALLOY)
        # Open roof trench. Two cooling towers stand above paired ducts.
        b((37, 104), (43, 50), (25, 40), AIR)
        b((37, 104), (42, 44), (25, 40), IRON)
        for x in range(38, 104, 4):
            b((x, x+2), (44, 46), (25, 40), SLATE)
        for z in (29, 36):
            self.tube((45, 99), 46, z, 1, BRASS)
            for x in (54, 69, 84):
                self.tube((x, x+2), 46, z, 2, STEEL)
        for x in (39, 88):
            b((x, x+14), (44, 51), (24, 40), TEAM)
            b((x+1, x+13), (47, 52), (24, 40), BONE)
            b((x+3, x+11), (47, 51), (23, 25), BLACK)
            b((x+2, x+12), (51, 52), (27, 40), BLACK)
            for z in range(27, 40, 3):
                b((x+2, x+12), (51, 52), (z, z+1), STEEL)
            for y in (47, 49):
                b((x+3, x+11), (y, y+1), (23, 24), STEEL)
        for x in (32, 102):
            b((x, x+3), (46, 48), (21, 40), TEAM)
        for x in (29, 99):
            b((x, x+5), (28, 32), (9, 12), TEAM)
            b((x+1, x+4), (29, 30), (9, 10), LIGHT)

    def fork(self):
        b = self.box
        # Rigid bearing yoke, with clearance around the moving disk.
        b((123, 134), (28, 40), (4, 14), TEAM)
        b((125, 132), (30, 39), (3, 6), ORANGE)
        b((132, 154), (31, 37), (5, 11), ALLOY)
        b((133, 154), (33, 35), (4, 6), LIGHT)
        b((150, 164), (28, 35), (4, 11), STEEL)
        for x in (133, 145, 153):
            b((x, x+2), (30, 38), (4, 12), SLATE)
        b((158, 168), (28, 34), (3, 16), IRON)
        b((160, 166), (28, 33), (2, 4), ORANGE)
        b((162, 164), (29, 32), (2, 3), STEEL)
        b((123, 145), (44, 51), (35, 40), SLATE)
        b((127, 144), (48, 52), (36, 40), ALLOY)
        b((140, 150), (31, 49), (36, 40), IRON)
        b((146, 151), (27, 38), (36, 40), STEEL)
        for x in (128, 138):
            b((x, x+2), (44, 52), (35, 40), ORANGE)

    def assemble(self, stock):
        self.interior()
        self.shell()
        self.fork()
        for z in range(40):
            n = NX*NY
            self.body[(79-z)*n:(80-z)*n] = self.body[z*n:(z+1)*n]
        self.drive(stock)
        return self.body



def panels(body):
    # 128 x 84 sheet. Both sides share a register, so do both roof shoulders.
    for x in range(25, 127):
        for y in range(15, 52):
            z = next((z for z in range(40) if body[index(x, y, z)]), None)
            if z is not None:
                yield (x-12, 54-y), (x, y, z), 5
        for z in range(40):
            y = next((y for y in range(51, 13, -1) if body[index(x, y, z)]), None)
            if y is not None:
                yield (x-12, 42+z), (x, y, z), 2


def guide(body, path):
    pitch = 12
    image = [[grid.KEY]*128 for _ in range(84)]
    for (u, v), p, side in panels(body):
        image[v][u] = grid.FINISH_RGB[body[index(*p)]]
    rows = [b''.join(bytes(c)*pitch for c in row) for row in image for _ in range(pitch)]
    path.write_bytes(grid.png(rows, 128*pitch, 84*pitch))


def sample_livery(path, read):
    # Decode the original rows first. The approved FFmpeg downscale shared
    # chroma across horizontal pairs, while Windows sampled one RGB pixel.
    # Keep centre luma and pair chroma explicitly, in integer BT.601 weights.
    width, height = grid.check_canvas(path, 32, 21)
    if width < 512:
        return read(path, 256, 168, native_size=(width, height))
    rows = read(path, width, 168, native_size=(width, height))
    centres = [(2*x+1)*width//512 for x in range(256)]
    pixels = []
    for y in range(168):
        for x in centres:
            p = rows[y*width + x]
            q = rows[y*width + (x ^ 1)]
            dy = sum((a-b)*weight for a, b, weight in zip(p, q, (299, 587, 114)))
            pixels.append(tuple(max(0, min(255, ((a+b)*1000+dy+1000)//2000))
                                for a, b in zip(p, q)))
    return pixels


def bake(body, path):
    read = runpy.run_path(str(Path(__file__).with_name('asset-studio.py')))['read_rgb']
    pixels = sample_livery(path, read)
    tiles = {}
    seen = set()
    mask = set()
    bevels = {}
    for (u, v), p, side in panels(body):
        x, y, z = p
        mask.add((u, v))
        if not (37 <= x < 106 and body[index(*p)] == BONE and y < 48 and (side == 5 or 15 <= z <= 24)):
            continue
        colors = []
        for dy in (0, 1):
            for dx in (0, 1):
                r, g, b = pixels[(2*v+dy)*256+2*u+dx]
                if r > 165 and g < 75 and b > 155:
                    raise ValueError(f'Background on protected panel at {p}')
                if r > 170 and r-b > 92:
                    f = ORANGE
                elif b-r > 60 and g > 155:
                    f = LIGHT
                elif r < 130 and b > r+15:
                    f = TEAM
                else:
                    f = BONE
                colors.append(f)
        # One tile per physical face. Do not write an adjacent corner twice.
        if colors == [BONE]*4 or p in seen:
            continue
        # Continue a painted stripe across the little risers of a bevel.
        if side == 5 and (y >= 40 or y < 29):
            pigment = max(colors, key=colors.count)
            for k in (z, 79-z):
                bevels[index(x, y, k)] = pigment
        seen.add(p)
        tiles[index(*p)] = (side, colors)
        if side == 2:
            colors = colors[2:] + colors[:2]
        tiles[index(x, y, 79-z)] = (4 if side == 5 else 2, colors)

    for i, color in bevels.items():
        body[i] = color
    art = {(u//2, v//2) for v in range(168) for u in range(256)
           for r, g, b in [pixels[v*256+u]] if not (r > 165 and g < 75 and b > 155)}
    overlap = len(art & mask) / len(art | mask)
    if overlap < 0.96 or len(tiles) < 400:
        raise ValueError('Unregistered livery')
    print(f'{overlap:.2%} silhouette overlap, {len(tiles)} microtiles')
    return ''.join(f'{i:05x}{side:x}' + ''.join(f'{f:x}' for f in codes)
                   for i, (side, codes) in sorted(tiles.items()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stock', type=Path)
    parser.add_argument('--guide', type=Path)
    args = parser.parse_args()
    stock = template(args.stock)
    body = Model().assemble(stock)
    if args.guide:
        guide(body, args.guide)
        return
    tiles = bake(body, DIR/'art.png')
    (DIR/'surface.bin').write_bytes(body)
    (DIR/'tiles.txt').write_text(tiles, encoding='ascii')


if __name__ == '__main__':
    main()
