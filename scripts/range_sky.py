"""Bake the upper hemisphere for the range lighting pass from the CC0 HDRI.
Source https://polyhaven.com/a/kloofendal_38d_partly_cloudy_puresky
Greg Zaal and Jarod Guest. Download the 4K Radiance .hdr before running.
"""
import hashlib
from pathlib import Path
import sys
import numpy as np


def hemisphere(path):
    raw = Path(path).read_bytes()
    if hashlib.sha256(raw).hexdigest() != '257fa01e23f33197156c4d69234a89111b143f747c8f1a356846256b747d150e':
        raise ValueError('Expected the original Kloofendal 38d 4K Pure Sky .hdr')
    src = memoryview(raw)
    offset = raw.index(b'-Y 2048 +X 4096\n') + len(b'-Y 2048 +X 4096\n')
    scan = np.empty((1024, 4, 4096), np.uint8)
    for row in scan:
        assert src[offset:offset+4] == b'\x02\x02\x10\x00'
        offset += 4
        for channel in row:
            x = 0
            dst = memoryview(channel)
            while x < 4096:
                n = src[offset]
                offset += 1
                if n > 128:
                    n -= 128
                    dst[x:x+n] = bytes([src[offset]]) * n
                    offset += 1
                else:
                    dst[x:x+n] = src[offset:offset+n]
                    offset += n
                x += n
    return np.ldexp(scan[:, :3].astype('f') + .5, scan[:, 3:4].astype('i') - 136)


def bake(rgb):
    # Store log radiance and a warm/cool axis. The GPU supplies the sun
    # disc. Clamp the solar core so low sun angles cannot show two suns.
    red, green, blue = rgb.transpose(1, 0, 2)
    light = (np.log2(np.minimum(green, 4.0)) + 4.0) / 6.0
    warmth = red / (red + blue)
    rg = np.stack((light, warmth), axis=-1)
    return np.rint(np.clip(rg, 0., 1.) * 255).astype('u1').tobytes()


if __name__ == '__main__':
    dest = Path(__file__).resolve().parents[1] / 'data/asset-studio/world/range-sky.bin'
    dest.write_bytes(bake(hemisphere(sys.argv[1])))
