"""Bake tree, wild grass and understorey cards with coverage-preserving mips.

Run python -B scripts/range_foliage.py CACHE after range_sources.py.
Requires the asset tools Python environment (NumPy, SciPy, Pillow).
"""
from math import cos, sin, pi
from pathlib import Path
from random import Random
import argparse

import numpy as np
from PIL import Image, ImageDraw
from scipy.ndimage import distance_transform_edt

if __package__:
    from . import range_sources, world_files
else:
    import range_sources
    import world_files

ROOT = Path(__file__).resolve().parents[1] / "data/asset-studio/world"
SIDE = 512


def photographs(home, stem, rects):
    diffuse = Image.open(home / f"{stem}_diff_1k.png").convert("RGBA")
    diffuse.putalpha(Image.open(home / f"{stem}_alpha_1k.png").convert("L"))
    return [diffuse.crop(box) for box in rects]


def cutout(image, leaf, x, y, width, height, angle, tint):
    # Local +Y along the twig. Tip at the top, root at the base.
    part = leaf.resize((width, height), Image.Resampling.LANCZOS)
    tex = np.asarray(part).copy()
    tex[:,:,:3] = np.clip(tex[:,:,:3]*tint,0,255)
    part = Image.fromarray(tex).rotate(-angle*180/pi, Image.Resampling.BICUBIC, expand=True)
    image.alpha_composite(part, (round(x-part.width/2), round(y-part.height/2)))


def branch(leafs, seed, shrub=False):
    rng = Random(seed)
    img = Image.new("RGBA", (SIDE,SIDE))
    draw = ImageDraw.Draw(img)

    def twig(x, y, angle, length, level):
        dx, dy = sin(angle), -cos(angle)
        end = x+dx*length, y+dy*length
        draw.line([(x,y), end], (90,76,51), width=(2,3,6)[level])
        for i in range(6):
            t = .16 + .153*i
            side = (-1)**i
            a = angle + side*rng.uniform(.36, 1.16)
            u, v = x+dx*t*length, y+dy*t*length
            if level:
                twig(u, v, a, length*rng.uniform(.39, .59)*(1.12-.34*t), level-1)
            else:
                r = rng.uniform(27,58) if shrub else rng.uniform(25,49)
                b = r*rng.uniform(.27,.53)
                lum = rng.uniform(.72,1.35)*(.89+.16*t)
                tint = np.array([1.13,1.18,1.37] if not shrub else [1.16,1.14,1.09])*lum
                cutout(img, rng.choice(leafs), u+r*.42*sin(a), v-r*.42*cos(a),
                       int(b),int(r),a,tint)
    twig(252,505,-.06,307,2)
    if shrub:
        twig(238,446,.35,254,2)
    return img


def rushes(seed, straw=False):
    """Dry sedge with seed heads and taller, upright waterside stems."""
    rng = Random(seed)
    img = Image.new("RGBA",(SIDE,SIDE))
    draw = ImageDraw.Draw(img)
    for i in range(84 if straw else 66):
        x = rng.uniform(182,330)
        foot = rng.uniform(470,518)
        extent = (x-256)*rng.uniform(.24,1.44) + rng.uniform(-141,141)
        ear = rng.random() < (.10 if straw else .055)
        height = rng.uniform(310,446) if ear else rng.triangular(112,417,262)
        height *= 1-.34*abs(extent)/200
        weight = rng.uniform(2.6,6.6) if straw else rng.uniform(3.1,10.2)
        tint = rng.uniform(.72,1.22)
        straw_tint = ear or rng.random() < (.68 if straw else .17)
        base = (191,159,93) if straw_tint else (117,137,69)
        mid = rng.uniform(-51,51)
        def point(t):
            return x+extent*t*t+mid*t, foot-height*(t+.14*sin(t*pi))
        def hue(t):
            return tuple(min(255,round(c*tint*(.51+.54*t))) for c in base)
        # A flowering stem must reach its seed head. Tapering to a one-
        # pixel leaf here broke the shaft even before alpha-tested mips.
        for k in range(10):
            t = k*.1
            draw.line((point(t),point(t+.1)), hue(t), max(7 if ear else 1,round(weight*(1-t*t))))
        if ear:
            a,b = point(1)
            draw.line((a,b+1,a+extent*.074,b-26),hue(.98),5)
            for k in range(9):
                slope = extent*.08
                u,v = a+slope*k*.11, b-3*k
                draw.line((u,v,u+(-1)**k*(7-k/2)+slope*.33,v-6),hue(.72+k*.043),3)
    return img


def meadow(sprays, seed=501243):
    img = Image.new("RGBA", (SIDE,SIDE))
    rng = Random(seed)
    draw = ImageDraw.Draw(img)
    # A mixture of golden dry inflorescences and two intact groups of
    # fine leaves. Leave gaps between the tussocks for the soil below.
    for i in range(63):
        x = rng.uniform(95,419)
        y = rng.uniform(481,523)
        high = rng.triangular(60,459,183)
        bend = (x-256)*.36 + rng.uniform(-85,85)
        width = rng.uniform(1,5)
        lum = rng.uniform(.50,1.0)
        color = (211,184,119) if i%4 == 0 else (139,155,89)
        def blade(t, side):
            return (x + bend*t*t + side*width*(1-t**1.5),
                    y - high*t + abs(bend)*.53*t**3)
        for j in range(7):
            a, b = j/7, (j+1)/7
            draw.polygon([blade(a,-1),blade(a,1),blade(b,1),blade(b,-1)],
                         tuple(round(c*lum*(.63+.45*b)) for c in color))
        if i%13 == 0 and high>160:
            u,v = blade(1,0)
            draw.line([blade(t/8,0) for t in range(9)],(153,144,75),width=5)
            draw.line([(u,v),(u+bend*.13,v-24)],(203,190,126),width=5)
    for i,(x,h,w) in enumerate(((265,346,460),(189,220,309),(376,198,293))):
        cutout(img,sprays[i],x,510-h//2,w,h,.032*(i-1),[1.54,1.42,1.61])
    return img


def sheets():
    """Load the original RGBA sources and verify coverage at runtime scale."""
    from hashlib import sha256
    import json
    home = ROOT/'range-sources'
    doc = json.loads((home/'sources.json').read_bytes())
    for item in doc['cutouts']:
        source = home / item['image']
        if sha256(source.read_bytes()).hexdigest() != item['image_sha256']:
            raise ValueError(f"Unexpected atlas: {source}")
        with Image.open(source) as img:
            assert img.mode == 'RGBA' and img.width == img.height
            sheet = img.resize((1024,1024),Image.Resampling.LANCZOS)
            a,b = item['grid']
            for row in range(b):
                for col in range(a):
                    region = np.asarray(sheet)[row*1024//b:(row+1)*1024//b,
                                               col*1024//a:(col+1)*1024//a]
                    coverage = np.mean(region[:,:,3]>106)
                    if not .04 < coverage < .78:
                        raise ValueError(f"Empty or opaque atlas tile {row},{col} in {source}")
            yield item['id'],sheet


def stem_links(a):
    """Trace short opacity-supported paths from seed heads back to a plant.

    A source alpha of 34..106 is visible before a mask test but fails the
    runtime cutoff. Promote only thin paths inside the same atlas cell.
    Unconnected islands, gaps between plants and original files stay intact.
    """
    from scipy.ndimage import label
    from scipy.sparse import csr_matrix
    from scipy.sparse.csgraph import dijkstra
    h, w = a.shape
    opaque = a > 106
    islands, _ = label(opaque, np.ones((3,3)))
    rooted = np.unique(islands[3*h//4:])
    loose = np.bincount(islands.ravel()) >= max(6, a.size//12000)
    loose[rooted] = False
    loose[0] = False
    roots = np.flatnonzero(opaque & (np.arange(h)[:,None] >= 3*h//4))
    links = np.zeros_like(opaque)
    if not loose.any() or not roots.size:
        return links
    # Match the eight-neighbour connectivity of the raster. No toroidal
    # neighbours here. The next sprig in the atlas is a different species.
    visible = a >= 34
    ids = np.arange(h*w).reshape(h,w)
    edges = []
    for dx,dy in [(1,0),(0,1),(1,1),(-1,1)]:
        src = np.s_[0:h-dy, max(0,-dx):w-max(0,dx)]
        dst = np.s_[dy:h, max(0,dx):w-max(0,-dx)]
        ok = visible[src] & visible[dst]
        edges.append((ids[src][ok], ids[dst][ok]))
    row, col = (np.concatenate(parts) for parts in zip(*edges))
    # Prefer the centre of faint stems to short routes across soft fringes.
    cost = 1.0 / (a.ravel().astype(float) + 1.)
    matrix = csr_matrix((cost[row]+cost[col],(row,col)), shape=(a.size,a.size))
    dist, parent, _ = dijkstra(matrix, directed=False, indices=roots, min_only=True,
                               return_predecessors=True)
    for k in np.flatnonzero(loose):
        pixels = np.flatnonzero(islands.ravel()==k)
        i = pixels[np.argmax(dist[pixels])]
        if np.isfinite(dist[i]):
            while i >= 0 and not links.flat[i]:
                links.flat[i] = True
                i = parent[i]
    return links


def bake(img, grid=(1,1), stems=()):
    tex = np.asarray(img).copy()
    side = img.width
    assert img.height == side and side & (side-1) == 0
    tex[:3,:,3] = tex[:,-3:,3] = tex[:,:3,3] = tex[-2:,:,3] = 0
    nx,nz = grid
    # Carry thin stalks through the first mip levels independently from
    # the usual alpha histogram. No extra texture, geometry or shader work.
    paths = {}
    for j,i in stems:
        y,x = i*side//nz, j*side//nx
        cell = tex[y:y+side//nz,x:x+side//nx,3]
        mask = stem_links(cell)
        if mask.any():
            paths[j,i] = mask
    solid = tex[...,3] > 106
    tex[...,:3] = tex[tuple(distance_transform_edt(~solid, return_distances=False,
                                                   return_indices=True))][...,:3]
    # Each crop has its own coverage. A global alpha cutoff made dense
    # rosettes swallow fine grasses as the camera rose.
    cells = solid.reshape(nz, side//nz, nx, side//nx)
    target = cells.mean(axis=(1,3))
    result = bytearray()
    rgba = tex.astype('f')/255
    rgba[...,:3] **= 2.2
    while True:
        n = len(rgba)
        rgb = rgba[...,:3]**(1/2.2)
        alpha = rgba[...,3:]
        a = alpha.copy()
        if n!=side and n>=max(nx,nz):
            for i,j in np.ndindex(nz,nx):
                cut = a[i*n//nz:(i+1)*n//nz,j*n//nx:(j+1)*n//nx]
                pivot = np.quantile(cut,1-target[i,j])
                cut *= min(2.4,.425/max(.1,pivot))
        mip = (side//n).bit_length()-1
        if mip < 4 and n >= max(nx,nz)*8:
            for (j,i), mask in paths.items():
                cut = a[i*n//nz:(i+1)*n//nz,j*n//nx:(j+1)*n//nx,0]
                radius = (.95, .53, .28, .23)[mip]
                support = np.clip(radius+.75-distance_transform_edt(~mask), 0,1)
                np.maximum(cut, support * (.86 if mip<3 else .57), out=cut)
                h,w = mask.shape
                paths[j,i] = mask.reshape(h//2,2,w//2,2).any(axis=(1,3))
        level = np.concatenate((rgb,np.clip(a,0,1)),axis=2)
        result.extend(np.rint(level*255).astype('u1').tobytes())
        if n == 1:
            return bytes(result)
        rgba = rgba.reshape(n//2,2,n//2,2,4).mean(axis=(1,3))


def bark(home):
    """Use a single registered source for colour, tangent normals and roughness."""
    if __package__:
        from .range_rocks import mip_bytes, unit
    else:
        from range_rocks import mip_bytes, unit
    range_sources.verify(home, ("tree_bark_03",))
    for kind in ("diff", "nor_gl", "arm"):
        with Image.open(home / f"tree_bark_03_{kind}_1k.jpg") as img:
            rgb = np.asarray(img.convert("RGB"), "f4")/255.
        if kind == "nor_gl":
            tangent = rgb*2.-1.
            tangent[:, :, :2] *= .78
            rgb = unit(tangent)
        if kind == "diff":
            # Keep lichen but neutralize the yellow cast under a bright sky.
            grey = rgb @ np.array([.26, .64, .1], dtype="f4")
            rgb = .34*rgb + .66*grey[..., None]
            rgb *= np.array([.64,.565,.48], dtype="f4") / np.median(rgb, axis=(0, 1))
            rgb = rgb.clip(0,1)**2.2
        if kind == "arm":
            # Preserve deep crevices without baking black rings into shade.
            rgb[:, :, 0] = .36+.64*rgb[:, :, 0]
            rgb[:, :, 1] = rgb[:, :, 1].clip(.63,.98)
            rgb[:, :, 2] = 0.
        buf = np.ones((1024,1024,4), dtype="f4")
        buf[:, :, :3] = rgb
        yield kind, mip_bytes(buf,kind)


def products(home):
    for kind, blob in bark(home):
        yield ROOT / f"range-bark-{kind}.rgba", blob
    range_sources.verify(home, ("shrub_02", "island_tree_01", "grass_medium_01"))
    leafs = photographs(home,"island_tree_01_leaves",[
        (18,16,145,432),(164,14,350,409),(362,18,498,374),
        (522,34,674,385),(695,14,844,437)])
    willow = photographs(home,"shrub_02",[(516,314,650,901),(653,402,802,907),(796,385,969,867)])
    sprays = photographs(home,"grass_medium_01",[
        (202,781,495,906),(595,781,818,881),(604,930,804,1021)])
    atlas = dict(sheets())
    # Eight separate UV islands. The dry side and the shore have distinct
    # tuft profiles, including two sparse sedges and woody sagebrush.
    scrub = Image.new("RGBA",(1024,1024))
    for i, patch in enumerate((branch(willow,38317,True), branch(willow,68101),
                               rushes(12731), rushes(48827,True))):
        scrub.paste(patch.resize((256,512), Image.Resampling.LANCZOS), (256*i,0))
        u,v = 512*(i%2),512*(i//2)
        region = atlas["steppe"].crop((u,v,u+512,v+512))
        scrub.paste(region.resize((256,512), Image.Resampling.LANCZOS), (256*i,512))
    floor = Image.new("RGBA",(1024,1024))
    grasses = (meadow(sprays), rushes(73310), rushes(93172,True),
               meadow(sprays[::-1],30191))
    for i, patch in enumerate(grasses):
        floor.paste(patch.resize((256,512), Image.Resampling.LANCZOS), (256*i,0))
        u,v = 512*(i%2),512*(i//2)
        # A single branch per bent surface. Three complete rosettes exposed
        # a solid straight line across the bend when viewed from the bank.
        region = atlas["shoots"].crop((u,v,u+512,v+512))
        # Leave a gutter so an adjacent fern cannot bleed into a lower mip.
        floor.paste(region.resize((248,498), Image.Resampling.LANCZOS), (256*i+4,519))
    for name,img in (("range-leaves",branch(leafs,93151)), ("range-scrub",scrub),
                     ("range-meadow",floor), ("range-pines",atlas["ponderosa"]),
                     ("range-needles",atlas["highland"])):
        # Needles and the open undersides of old pines have very different
        # fill ratios. A dense bough must not set the cutoff of a bare twig.
        grid = {"range-meadow": (4,2), "range-scrub": (4,2),
                "range-pines": (4,2), "range-needles": (2,2)}.get(name, (1,1))
        # Reconnect only alpha-supported stems, including the thin panicles.
        stems = {"range-scrub": [(1,1)],
                 "range-meadow": [(i,1) for i in range(4)]}.get(name, [])
        yield ROOT / f"{name}.rgba", bake(img, grid, stems)
        print(name, round(np.mean(np.asarray(img)[:,:,3]>106),3))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    world_files.finish(products(args.cache), verify=args.verify)
