"""Phase 4 detail pass over the approved V9 control meshes. +X nose, Z up, metres."""
import json
from pathlib import Path
import re

import numpy as np
from scipy.spatial import cKDTree

from aaa_audit import glb_chunks
import vxm2_compile as vx

# Dedicated 256 px high trim lane at the foot of the VXM2 atlas.
TRIMS = ("well", "gun", "steel", "ceramic", "blue", "ice", "hot", "bay",
         "tread", "hydraulic", "vent", "iff", "olive", "slab", "bronze", "scute")


def unit(v):
    return v / np.maximum(1e-12, np.linalg.norm(v, axis=-1, keepdims=True))


def convert(v):
    return v[..., [0, 2, 1]] * [1, 1, -1]


class Sculpt:
    def __init__(self, path):
        doc, _ = glb_chunks(path)
        v, n, uv, tan, f, self.layer, self.flags, self.pivot = vx.load_glb_merged(path)
        self.p = v[f][:, :, [0, 2, 1]] * [1, -1, 1]
        self.n = n[f][:, :, [0, 2, 1]] * [1, -1, 1]
        self.uv = uv[f]
        if self.uv[..., 1].max() >= 15/16:
            raise ValueError("V9 control overlaps the reserved trim lane")
        self.tan = tan[f]
        self.keep = np.ones(len(f), bool)
        self.extra = []
        self.center = self.p.mean(1)
        self.mat = np.concatenate([
            np.repeat(doc["materials"][prim["material"]]["name"].split(".")[0],
                      doc["accessors"][prim["indices"]]["count"]//3)
            for node in doc["nodes"] for prim in doc["meshes"][node["mesh"]]["primitives"]])
        # Cycles samples omit emitters. Only exact centroid matches may inherit panel IDs.
        root = Path(path).parent
        plan = json.loads((root/"surface-plan.json").read_text("utf8"))
        with np.load(root/"samples/surface.npz") as samples:
            dist, idx = cKDTree(samples["xyz"].mean(1)).query(self.center)
            names = np.array([a["name"] for a in plan])[samples["panel"][idx]]
            self.names = np.where(dist < 1e-5, names, "")

    def select(self, pattern):
        match = re.compile(pattern).search
        return np.fromiter((bool(match(s)) for s in self.names), bool, len(self.names))

    def trim(self, mask, name, coords=None):
        if coords is None:
            coords = np.array([[0, 0], [1, 0], [1, 1]])
        self.uv[mask] = self.texcoords(name, coords)

    @staticmethod
    def texcoords(name, coords):
        return (np.asarray(coords)*.84 + .08 + [TRIMS.index(name), 15])/16

    def faces(self, points, material, normals=None, uv=None, flags=0):
        p = np.asarray(points, float).reshape(-1, 3, 3)
        if normals is None:
            face = unit(np.cross(p[:, 1]-p[:, 0], p[:, 2]-p[:, 0]))
            normals = np.repeat(face[:, None], 3, axis=1)
        if uv is None:
            uv = np.broadcast_to([[0., 0.], [1., 0.], [1., 1.]], (len(p), 3, 2))
        if material != "shield_dome":
            uv = self.texcoords(material, uv)
        self.extra.append((p, np.asarray(normals), uv, flags))

    def quad(self, p, mat, flags=0):
        ix = [[0, 1, 2], [0, 2, 3]]
        self.faces(np.array(p)[ix], mat, uv=np.array([[0, 0], [1, 0], [1, 1], [0, 1]])[ix],
                   flags=flags)

    def beam(self, a, b, width, height, mat, bevel=.008, up=(0, 0, 1)):
        a, b = np.array(a), np.array(b)
        w = unit(b-a)
        u = unit(np.cross(up, w))
        if np.linalg.norm(u) < .1:
            u = np.array([1., 0., 0.])
        v = np.cross(w, u)
        x, y = width/2, height/2
        k = min(bevel, x*.65, y*.65)
        ring = np.array([u*i + v*j for i, j in ((x-k,-y),(x,-y+k),(x,y-k),(x-k,y),
                                                  (-x+k,y),(-x,y-k),(-x,-y+k),(-x+k,-y))])
        for i in range(8):
            c, d = ring[i-1], ring[i]
            self.quad([a+c, a+d, b+d, b+c], mat)
            self.faces([[a, a+d, a+c], [b, b+c, b+d]], mat)

    def tube(self, a, b, radius, mat, inner=0, segments=16):
        """A turned barrel or bored annular sleeve with a bevel on each shoulder."""
        a, b = np.array(a), np.array(b)
        w = unit(b-a)
        u = unit(np.cross(np.eye(3)[np.argmin(abs(w))], w))
        v = np.cross(w, u)
        t = np.arange(segments)*2*np.pi/segments
        ray = np.cos(t[:, None])*u + np.sin(t[:, None])*v
        k = min((radius-inner)*.32, .012, np.linalg.norm(b-a)*.22)
        profile = [(a, inner), (a, radius-k), (a+k*w, radius), (b-k*w, radius),
                   (b, radius-k), (b, inner)]
        if inner:
            profile.append(profile[0])
        for (c, r), (d, s) in zip(profile, profile[1:]):
            lo, hi = c+r*ray, d+s*ray
            ln, hn = np.roll(lo, -1, 0), np.roll(hi, -1, 0)
            if r:
                self.faces(np.stack((lo, ln, hn), 1), mat)
            if s:
                self.faces(np.stack((lo, hn, hi), 1), mat)

    def dome(self, x, y, z, radius, height):
        # Discard both the legacy solid and the bright opaque geodesic struts.
        px, py, pz = self.center.T
        self.keep &= ~((self.mat == "shield_pane") |
                       ((pz > z+.006) & (np.hypot(px-x, py-y) < radius+.03)))
        for h, top, r, inner, mat in [(-.036, .008, 1.04, .86, "steel"),
                                      (.006, .023, .98, .92, "blue"),
                                      (-.025, .001, .86, 0, "well"),
                                      (.000, .013, .56, .48, "ice")]:
            self.tube((x,y,z+h), (x,y,z+top), radius*r, mat, radius*inner, 32)
        # Azimuthal equidistant disk. No pole singularity or meridian seam.
        def sample(i, j):
            t, phi = i*np.pi/24, j*np.pi/24
            d = np.array([np.cos(phi), np.sin(phi)])
            n = np.r_[d*np.sin(t), np.cos(t)]
            axes = np.array([radius, radius, height])
            return [x, y, z]+axes*n, unit(n/axes), .5+.49*(i/12)*d
        for i in range(12):
            for j in range(48):
                outer = [sample(i+1, j), sample(i+1, j+1)]
                for tri in [[sample(i, j), *outer]] + (
                        [[sample(i, j), outer[1], sample(i, j+1)]] if i else []):
                    points, norms, uv = map(np.array, zip(*tri))
                    self.faces([points], "shield_dome", [norms], uv[None], vx.ENERGY_SHIELD_FLAG)

    def drone(self, x, y, z, side):
        # Lit rail carriage, separate central fuselage, four ducted rotors and optic.
        for dx in (-.22, .22):
            self.beam((x+dx,y-.19*side,z-.085), (x+dx,y+.125*side,z-.085), .055,.045,"steel")
            self.beam((x+dx,y-.19*side,z-.06), (x+dx,y+.125*side,z-.06), .023,.012,"blue")
        self.beam((x-.125,y,z), (x+.125,y,z), .135,.10,"ceramic",.028)
        self.beam((x-.058,y+.07*side,z), (x+.058,y+.07*side,z), .018,.037,"ice")
        for dx in (-.156, .156):
            for dy in (-.083, .083):
                a, b = x+dx, y+dy
                self.beam((x,y,z), (a,b,z), .035,.028,"gun")
                self.tube((a,b,z-.022), (a,b,z+.019), .073,"steel",.049,12)
                self.tube((a,b,z-.013), (a,b,z+.011), .048,"blue",.031,12)

    def arrays(self, split):
        k = self.keep
        p, n, uv, tan = convert(self.p[k]), convert(self.n[k]), self.uv[k], self.tan[k]
        t = np.concatenate([a[0] for a in self.extra])
        tn = np.concatenate([a[1] for a in self.extra])
        tu = np.concatenate([a[2] for a in self.extra])
        flags = np.concatenate([np.full(len(a[0]), a[3], "u1") for a in self.extra])
        layers = (t[:, :, 2].mean(1) >= split).astype("u1")
        pos, normal = convert(t), convert(tn)
        idx = np.arange(3*len(t)).reshape(-1, 3)
        tangents = vx.compute_tangents(pos.reshape(-1,3), normal.reshape(-1,3), tu.reshape(-1,2), idx)
        return (np.vstack((p,pos)).reshape(-1,3), np.vstack((n,normal)).reshape(-1,3),
                np.vstack((uv,tu)).reshape(-1,2), np.vstack((tan.reshape(-1,4),tangents)),
                np.arange((len(p)+len(t))*3).reshape(-1,3), np.r_[self.layer[k],layers],
                np.r_[self.flags[k],flags])
