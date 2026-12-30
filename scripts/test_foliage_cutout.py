"""Small CPU checks for the projected cutout and foliage specular only."""
from pathlib import Path
import numpy as np
import unittest

ROOT = Path(__file__).resolve().parents[1]
PBR = Path("patches/bevy_pbr/src/render")
ATLAS = ROOT / Path("data/asset-studio/world")


def smooth(x):
    x = np.clip(x,0.,1.)
    return x*x*(3.-2.*x)


def threshold(u,v):
    x = 67*u + 25*v
    y = -21*u + 59*v + 32
    ids = (x.astype(np.uint32) + 257*y.astype(np.uint32))[...,None]+np.array([0,1,257,258],np.uint32)
    bits = ids * np.uint32(0x9e3779b9)
    bits = (bits ^ (bits >> 16)) * np.uint32(0x7feb352d)
    bits = (bits ^ (bits >> 15)) * np.uint32(0x846ca68b)
    a,b,c,d = np.moveaxis((bits>>16).astype("f")/65536.,-1,0)
    x,y=x%1,y%1
    f=smooth(((1-x)*a+x*b)*(1-y)+((1-x)*c+x*d)*y)
    return .5*(f+smooth(f))


def response(ndotv):
    # Isolate the directional dielectric Fresnel term before multiple scattering.
    # F90=49.5*F0 <1 for both. The unchanged GGX D, V and Schlick interpolation
    # cancel from the ratio (non-metallic material).
    r = .19 * (.4+.6*smooth((ndotv+.24)/.52))
    return .16*r*r/(.16*.19*.19)


class TestCrown(unittest.TestCase):
    def test_mask(self):
        for name,side,n in [("needles",1024,2),("leaves",512,1)]:
            alpha = np.fromfile(ATLAS/f"range-{name}.rgba",np.uint8,count=side**2*4)[3::4].reshape(side,side)
            for chart in range(n*n):
                j,i=divmod(chart,n)
                w=side//n
                y,x=np.nonzero(alpha[j*w:(j+1)*w,i*w:(i+1)*w]>=108)
                u=(x.astype("f")+i*w+.5)/side
                v=(y.astype("f")+j*w+.5)/side
                t=threshold(u,v)
                levels=np.arange(.025,1.,.025)
                residual=np.searchsorted(np.sort(t),levels)/len(t)-levels
                self.assertLess(abs(residual).max(),.06)
                self.assertLessEqual(t.max(),1.)
                self.assertGreaterEqual(t.min(),0.)

    def test_reflectance(self):
        x=np.arange(-100,101)/100
        scale=response(x)
        self.assertTrue(np.all(np.diff(scale)>=0))
        self.assertTrue(np.allclose(scale[x<-.24],.16))
        self.assertTrue(np.allclose(scale[x>=.28],1.))

    def test_shared_prepass(self):
        path=ROOT/PBR
        funcs=(path/"pbr_functions.wgsl").read_text(encoding="utf8")
        camera=funcs.split("fn camera_foliage_cutout(")[1].split("fn alpha_discard(")[0]
        self.assertTrue(all(s in camera for s in ["0x4c46u", "NORMAL_PREPASS", "MAY_DISCARD",
                           "VERTEX_UVS_A", "VERTEX_OUTPUT_INSTANCE_INDEX", "clip_from_view", "smoothstep(.60 * limit",
                           "d2 >= limit * limit","dot(in.uv", "0x9e3779b9u", "0x7feb352du", "0x846ca68bu"]))
        self.assertTrue(all(s not in camera for s in ["in.position.xy","textureSample","dpdx","dpdy"]))
        for file in ["pbr.wgsl","pbr_prepass.wgsl"]:
            self.assertIn("camera_foliage_cutout(in);",(path/file).read_text(encoding="utf8"))
        material=(path/"pbr_fragment.wgsl").read_text(encoding="utf8")
        self.assertIn("smoothstep(-0.24, 0.28, dot(pbr_input.N, pbr_input.V))", material)
        self.assertIn("material.reflectance *= mix(0.40, 1.0, facing);", material)
        self.assertIn("material.diffuse_transmission *=",material)


if __name__=="__main__":
    unittest.main()
