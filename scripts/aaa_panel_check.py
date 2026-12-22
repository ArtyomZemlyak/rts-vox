"""Audit decoded hero panel interiors for repeated pigment or roughness crops."""
import argparse
import json
from pathlib import Path

import numpy as np
from scipy import fft, ndimage as nd

from aaa_audit import read_vxm
from aaa_recipe import FINISHES
from aaa_uv import raster


def bandpass(field, mask):
    """Remove a fitted plane and retain 1–8 sample mottling inside the mask."""
    y, x = np.indices(field.shape)
    basis = np.stack((np.ones_like(x), x, y), axis=-1)
    fit = np.linalg.lstsq(basis[mask], field[mask], rcond=None)[0]
    residual = (field - basis @ fit) * mask

    def blur(radius):
        weight = nd.gaussian_filter(mask.astype(float), radius)
        return nd.gaussian_filter(residual, radius) / np.maximum(weight, .001)

    return (blur(.7) - blur(3.5)) * mask


def spectra(fields, mask):
    """Pad for a three-sample translation in either direction, without wrap."""
    planes = np.stack([mask, *fields, *(f*f for f in fields)]).astype('f')
    return fft.rfft2(planes, s=(72, 72))


def match(a, b, overlap):
    # Compute local Pearson NCC on each intersection. Reusing the spectra
    # avoids materializing a 49 x 64 x 64 stack for every panel pair.
    lhs = [0, 1, 0, 3, 0, 1, 2, 0, 4, 0, 2]
    rhs = [0, 0, 1, 0, 3, 1, 0, 2, 0, 4, 2]
    corr = fft.irfft2(a[lhs] * b[rhs].conj())
    window = np.arange(-3, 4)
    corr = corr[:, window[:, None], window]
    count = np.maximum(1, np.rint(corr[0]))
    result = []
    for offset in (1, 6):
        x, y, xx, yy, xy = corr[offset:offset+5]
        vx, vy = xx - x*x/count, yy - y*y/count
        valid = (count >= overlap) & (vx > 1e-8*count) & (vy > 1e-8*count)
        ncc = (xy - x*y/count) / np.sqrt(np.maximum(1e-18, vx*vy))
        result.append(float(np.clip(ncc[valid].max(initial=0), 0, 1)))
    return result


def compare(panels):
    prepared = {}
    for key, (fields, mask) in panels.items():
        filtered = [bandpass(f, mask) for f in fields]
        prepared[key] = (spectra(filtered, mask), filtered, mask)
    worst = {name: dict(score=0.) for name in ('light', 'rough')}
    for key, (_, fields, mask) in prepared.items():
        for flip in (False, True):
            for turn in range(4):
                def rotate(a):
                    return np.rot90(a[:, ::-1] if flip else a, turn)
                b = spectra([rotate(f) for f in fields], rotate(mask))
                for other, (a, _, valid) in prepared.items():
                    if other >= key:
                        continue
                    scores = match(a, b, .5*max(valid.sum(), mask.sum()))
                    for name, value in zip(worst, scores):
                        if value > worst[name]['score']:
                            worst[name] = dict(score=value, pair=[other, key], flip=flip, turn=turn)
    n = len(panels)
    return dict(panels=n, pairs=n*(n-1)//2, worst=worst,
                passed=n >= 2 and max(row['score'] for row in worst.values()) <= .80)


def patches(root, model):
    """Average mip-zero samples onto 64² grids in panel-local physical XY."""
    baked = root/'baked'
    rows = json.loads((baked/'surface-plan.json').read_text(encoding='utf8'))
    story = json.loads((baked/'story.json').read_text(encoding='utf8'))
    decals = {story['serial'], *story['other'][:1]}
    maps = read_vxm(root/'studio/model.vxm')['maps']
    with np.load(baked/'samples/surface.npz') as data:
        xyz, uv, panel, names, normals = (data[key] for key in
            ('xyz', 'uv', 'panel', 'materials', 'normals'))
    edge = xyz[:, 1:] - xyz[:, :1]
    area = np.abs(np.cross(edge[:, 0], edge[:, 1])[:, 2]) * .5
    eligible = (names == FINISHES[model].primary) & (normals[:, 2] > .42)
    hero = np.bincount(panel, area*eligible, minlength=len(rows)) >= .09
    owner = raster(uv, 4096, owners=True)
    use = np.r_[False, eligible & hero[panel]]
    y, x = np.nonzero(use[owner])
    faces = owner[y, x] - 1
    ids = panel[faces]
    order = ids.argsort()
    limits = np.searchsorted(ids[order], np.arange(len(rows)+1))
    inverse = np.linalg.pinv(uv[:, 1:]-uv[:, :1])
    out = {}
    for i in np.flatnonzero(hero):
        take = order[limits[i]:limits[i+1]]
        if len(take) < 512:
            continue
        sx, sy, f = x[take], y[take], faces[take]
        delta = (np.stack((sx, sy), 1)+.5)/4096 - uv[f, 0]
        w = np.einsum('ij,ijk->ik', delta, inverse[f])
        p = xyz[f, 0, :2] + np.einsum('ij,ijk->ik', w, edge[f, :, :2])
        gx, gy = np.minimum(63, 64*(p-p.min(0))/np.maximum(np.ptp(p, axis=0), .001)).astype(int).T
        index = 64*gy+gx
        count = np.bincount(index, minlength=4096)
        mask = nd.binary_erosion(count.reshape(64, 64) > 0, iterations=2)
        key = rows[i]['id']
        if key in decals:
            mask[22:42, 12:52] = False
        if mask.sum() < 512:
            continue
        rgb = maps['albedo'][sy, sx].astype(float)/255
        linear = np.where(rgb <= .04045, rgb/12.92, ((rgb+.055)/1.055)**2.4)
        luma = linear @ [.2126, .7152, .0722]
        light = np.where(luma > (6/29)**3, 116*np.cbrt(luma)-16, 903.2963*luma)
        rough = maps['orm'][sy, sx, 1]/255.
        fields = [(np.bincount(index, channel, minlength=4096)/np.maximum(1, count)).reshape(64, 64)
                  for channel in (light, rough)]
        out[key] = fields, mask
    return out


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('model', choices=FINISHES)
    parser.add_argument('run', type=Path)
    args = parser.parse_args()
    result = compare(patches(args.run, args.model))
    print(json.dumps(result, indent=2))
    if not result['passed']:
        raise SystemExit(1)
