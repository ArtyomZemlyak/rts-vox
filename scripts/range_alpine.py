"""An original five-kilometre divide for Proving Ground.

All distances in this module are in decimetres. Height samples cover the
whole landscape once. The sandstone benches at the playable edge retain
their own bedding and connect to a deeply incised, colder granite highland.
"""
from hashlib import sha256
from pathlib import Path

import zlib

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter as blur, map_coordinates

if __package__:
    from . import terrain_relief_v6 as relief, range_divide as granite, range_massif as measured
else:
    import terrain_relief_v6 as relief, range_divide as granite, range_massif as measured


SOURCE = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-sources/divide.jpg"
DIGEST = "bdfd4e4f0d3da0cded07d9a75670b72b55722f5096f164bb7d743df790c274b8"
SPAN = 50000.
LIFT = 7690.


def grade(a, b, x):
    s = np.clip((x-a)/(b-a), 0., 1.)
    return (3.-2.*s)*s*s


def deglaciate(raw):
    """Preserve narrow divides while removing single-code JPEG shelves."""
    if raw.ndim != 2 or raw.shape[0] != raw.shape[1] or raw.dtype != np.uint8:
        raise ValueError("Expected square single-channel 8-bit elevation data")
    level = relief.dequantise_projected(raw) / 255.
    # Preserve the intact summit. Snow cover is calculated by the renderer.
    h = blur(level, .91)
    trunk = blur(h, 6.5)
    shoulder = blur(h, 27.)
    # Increase the relief of connected buttresses, not isolated bright pixels.
    height = np.maximum(0., (shoulder-.071)*1.01 + 1.21*(trunk-shoulder)
                        + 1.46*(h-trunk) + .42*(level-h))
    delta, masks, stats = relief.erode_offline_delta(
        height, LIFT/SPAN, seed=16147, droplets=79000, thermal_iters=5, talus_deg=54.)
    wear = masks['wear']
    fine = height + delta*(.4 + .54*wear)
    # Detach tributaries from the ice-scoured basin floor. On an arête
    # the fresh fracture remains exposed rather than collecting debris.
    trench = np.clip((blur(fine, 2.4)-fine)*37., 0., 1.)
    wash = grade(.03, .32, fine)*(.0048*wear*trench-.0019*masks['deposit'])
    return (np.maximum(0., fine-wash)*LIFT).astype('f')


def sculpt(control, scan, sandstone):
    """Orient the long axis across the front of the gameplay camera.

    u and v span the five-kilometre reserve once. The lower western valley
    in the measured tile is a saddle through which both suns can enter.
    Reserve a much lower spur to the south so it never screens the armies.
    """
    if scan.shape != (granite.SIZE, granite.SIZE) or np.any(scan[:, 440:] <= 0):
        raise ValueError("Incomplete coverage in the granite source window")
    if sandstone.shape != (625,625):
        raise ValueError("Expected the original southern sandstone survey")
    n = len(control)
    v,u = (np.indices((n,n), dtype='f')+.5)/n

    def follow(field, a, b):
        return map_coordinates(field, (b*len(field)-.5, a*len(field)-.5),
                               mode='nearest', order=1)
    # The summit is near (738,856) in source cells. Avoid all nodata on
    # the western side. Only the lower side fades into the foreland.
    a = .5908+.858*(.844-v)-.082*(u-.532)
    b = .6852+.632*(u-.532)+.027*(v-.844)
    alt = follow(scan,a,b)
    massif = blur(alt,18.)
    brow = blur(alt,2.7)
    line = blur(control,24.)
    # Bend the head of the valley away from the northern approaches.
    # Derive the sweep of the apron from the two elevation fields.
    # The upper cirque and summit retain their original amplitude.
    neck = grade(.247,.427,u)*(1.-grade(.611,.768,u))
    sweep = .011*np.tanh((massif-3340.)/320.)+.009*np.tanh((line-2450.)/670.)
    outlet = (1.-grade(.88,.996,a))*grade(.492+(.105+sweep)*neck,
                                        .735+(.113+.66*sweep)*neck,v)
    fold = blur(control,6.1)-line
    lost = np.maximum(0.,control-blur(control,3.8))
    # Derive ledges from breaks of slope in the measured watershed. A
    # convex rib and the incision below it share their line of strike.
    # Limit the relief on already vertical cliffs. No periodic terrace
    # function or displacement of the valley centre line.
    near = blur(alt,1.18)
    shoulder = blur(alt,7.4)
    rib = near-brow
    wall = brow-shoulder
    relief = 123.*np.tanh((1.91*rib+.91*wall)/35.)
    rocky = grade(2580.,3140.,shoulder)
    crest = 3.86*(alt-2480.)+2.86*(alt-brow)+1.62*(brow-massif)
    crest += rocky*relief
    crest += .068*(line-2650.) + .087*fold
    crest = np.maximum(0., crest)
    # A tilted cross-section through the Colorado Plateau on the opposite
    # bank. Sample it once without reflected or repeated coordinates.
    s = .11+.797*u+.076*(v-.29)
    t = .16+1.169*(.57-v)-.097*(u-.41)
    bluff = follow(sandstone,s,t)
    block = bluff-blur(bluff,5.2)
    blocks = 1.83*bluff+1.78*block+67.*np.tanh(block/28.)
    blocks = np.maximum(0.,blocks)
    # Carry the braided drainage through the low saddle to the southern
    # scarps. Open joint lines stop before reaching the glacial cirques.
    plate = control-blur(control,5.1)
    foreland = .268*line+.37*fold+.044*lost
    foreland += (.31*plate+74.*np.tanh(plate/125.))*(1.-grade(.61,.752,v))
    foreland = np.maximum(0.,foreland)
    low = grade(.295,.581,v)
    basin = (1.-low)*(.84*blocks+.29*foreland) + low*foreland
    # Tighten the western saddle while keeping depth on either side.
    pass_through = grade(.108,.025,abs(u+v-1.024))*grade(.63,.78,v)
    skirt = grade(.538,.799,v)*grade(.14,.46,u)
    high = basin*(1.-.86*skirt) + outlet*crest
    return ((1.-.32*pass_through)*high).astype('f')


def divide(path=SOURCE):
    if sha256(path.read_bytes()).hexdigest() != DIGEST:
        raise ValueError(f"Unverified divide. Check the source manifest for {path.name}")
    with Image.open(path) as src:
        if src.size != (1024, 1024):
            raise ValueError(f"Wrong extent for {path.name}")
        raw = np.asarray(src.convert("L"))
    uplift = np.frombuffer(zlib.decompress(measured.DEST.read_bytes()),
                           '>u2',625*625).reshape(625,625).astype('f')
    return sculpt(deglaciate(raw),granite.read(),uplift)


def splice(x, z, run, hill, mountain):
    """Share a continuous profile across both resolutions, in dm.

    Ease out of the near scarp over a broad distance. A channel can cross
    the join without switching between relief sources at every rock lip.
    """
    if mountain is None:
        return hill
    n = len(mountain)
    u = (x-5000.)/SPAN+.5
    v = (z-5000.)/SPAN+.5
    massif = map_coordinates(mountain, (n*v-.5, n*u-.5), order=1, mode="nearest")
    # Let the measured river reach the open plain on either side of the
    # bases. Move the transition with the actual slopes of the two valleys.
    fan = grade(.535,.304,v)
    folded = np.minimum(hill,790.) - np.minimum(massif,790.)
    first = 1380. + 555.*fan + .46*folded
    reach = 5910. + 2310.*fan + .72*folded
    weight = grade(first,reach,run)
    upper = massif*(.41+.59*grade(875.,8200.,run))
    apron = grade(790.,4190.,run)
    target = upper+92.*apron
    return hill+weight*(target-hill)
