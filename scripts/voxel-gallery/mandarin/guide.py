"""Generate a neutral registration sheet directly from the agent's rest grid."""

import subprocess
from pathlib import Path

from agent import SIZE, chassis


def project(cells):
    _nx, ny, nz = SIZE
    maps = [{} for _ in range(3)]
    for x, y, z in cells:
        for index, (u, v, d) in enumerate(
            ((x, z, y), (x, ny - y - 1, z), (nz - z - 1, ny - y - 1, x))
        ):
            view = maps[index]
            view[u, v] = max(d, view.get((u, v), -1))
    return maps


def write_guide(path):
    panel = 768
    data = bytearray(b"\xff\x00\xff" * (4 * panel**2))
    nx, ny, nz = SIZE
    maps = project(chassis()[0])
    for i, (w, h, d) in enumerate(
        ((nx, nz, ny), (nx, ny, nz), (nz, ny, nx), (nx, ny, nz))
    ):
        scale = (panel - 72) // max(w, h)
        a = panel * (i % 2) + (panel - w * scale) // 2
        b = panel * (i // 2) + (panel - h * scale) // 2
        for (u, v), depth in maps[1 if i == 3 else i].items():
            value = 42 + (depth * 206) // d
            stripe = bytes([value] * 3) * scale
            for r in range(scale):
                j = 3 * (a + u * scale + (b + v * scale + r) * panel * 2)
                data[j : j + len(stripe)] = stripe
    subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            "1536x1536",
            "-i",
            "-",
            "-frames:v",
            "1",
            str(path),
        ],
        input=data,
        check=True,
    )


if __name__ == "__main__":
    dest = Path(__file__).resolve().parents[3] / "out/three/guide.png"
    dest.parent.mkdir(parents=True, exist_ok=True)
    write_guide(dest)
