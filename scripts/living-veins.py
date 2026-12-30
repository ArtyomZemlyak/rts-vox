"""Bake the holdfast and audit the Living Veins RON. No game or GPU required."""
import argparse
import json
import re
import os
import subprocess
from pathlib import Path

try:
    from studio_polypore import CELL_MM, CORE, CORE_SIZE, NX, NY, NZ, holdfast
except ModuleNotFoundError:
    from scripts.studio_polypore import CELL_MM, CORE, CORE_SIZE, NX, NY, NZ, holdfast

ROOT = Path(__file__).resolve().parents[1]
FIELD = ROOT / "data/range-living-veins.ron"


def audit_body(grid):
    assert len(grid) == NX * NY * NZ
    assert grid.count(CORE) == CORE_SIZE ** 3
    assert all(code == 0 or code == CORE or code & 15 == 1 for code in grid)
    # Validate against the same six face neighbours accepted by the unit volume.
    remaining = bytearray(grid)
    stack = [grid.index(CORE)]
    while stack:
        i = stack.pop()
        if not remaining[i]:
            continue
        remaining[i] = 0
        for stride, size in ((1, NX), (NX, NY), (NX * NY, NZ)):
            p = i // stride % size
            if p and remaining[i - stride]:
                stack.append(i - stride)
            if p + 1 < size and remaining[i + stride]:
                stack.append(i + stride)
    assert not any(remaining), f"detached voxels: {sum(map(bool, remaining))}"
    print(f"Holdfast: {sum(map(bool, grid))} connected voxels, core {grid.count(CORE)}")


def body_span(scene):
    # Ignore comments without shifting any byte range in the source text.
    clean = re.sub(r'//[^\r\n]*', lambda m: ' ' * len(m[0]), scene)
    body = re.search(r'\bunit_bodies\s*:\s*\{\s*0\s*:\s*\(([^{}]*?)\)\s*,?\s*(?=\d+\s*:|\})', clean)
    if not body:
        raise ValueError("expected the holdfast at unit_bodies[0]")
    match = re.search(r'\bvoxels\s*:\s*Some\(\s*"([0-9a-fA-F]*)"\s*\)', body[1])
    fields = re.sub(r'\s+', '', body[1])
    required = (f"size:({NX},{NY},{NZ})", f"core_size:{CORE_SIZE}",
                f"cell_mm:Some({CELL_MM})", "surface:Some(Polypore)")
    if not match or any(tag not in fields for tag in required):
        raise ValueError("expected a marked Studio Polypore with the original grid and pitch")
    return body.start(1) + match.start(1), body.start(1) + match.end(1)


def selected_grid(scene, form):
    """Existing authored bodies retain their physical profile on a normal re-bake."""
    if form is None:
        begin, end = body_span(scene)
        payload = scene[begin:end].lower()
        if not payload or payload == "00" * (NX * NY * NZ):
            return holdfast()  # First bake into a marked, empty Studio slot.
        if payload == holdfast().hex():
            return holdfast()
        if payload != holdfast(buttressed=True).hex():
            raise ValueError("Нестандартное тело Polypore в слоте 0. Файл не изменён. "
                             "Для замены явно укажите --bake --form standard или --bake --form buttressed.")
        form = "buttressed"
    return holdfast(buttressed=form == "buttressed")


def checked_body(scene, grid, bake=False):
    """Replace only body 0's hex payload. Keep the material mode and every other byte."""
    begin, end = body_span(scene)
    encoded = grid.hex()
    if not bake:
        if encoded != scene[begin:end].lower():
            raise ValueError("Studio body differs; inspect or re-bake")
        return scene
    return scene[:begin] + encoded + scene[end:]


def find_checker(path):
    if path is None:
        configured = os.environ.get("RTS_VOX_GEOLOGY_CHECK")
        if configured:
            path = Path(configured)
        else:
            exe = "geology-check.exe" if os.name == "nt" else "geology-check"
            target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
            for profile in ("debug", "release"):
                candidate = target / profile / "examples" / exe
                if candidate.is_file():
                    path = candidate
                    break
    if path is None or not path.is_file():
        raise SystemExit("Missing geology-check. Build cargo build -p sim-cli --example geology-check "
                         "and pass --checker PATH, or explicitly select --body-only.")
    return path.resolve()


def physical_audit(scene, stock, checker, base_x=None):
    # Send the proposed bake, preserving the source until the engine accepts it.
    command = [str(find_checker(checker)), "--living", "-", "--stock", str(stock.resolve())]
    if base_x is not None:
        command.extend(("--base-x", str(base_x)))
    subprocess.run(command, input=scene.encode("utf-8"), check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--form", choices=["standard", "buttressed"], help="select a specific physical profile")
    parser.add_argument("--bake", action="store_true", help="replace only the Studio voxel string")
    parser.add_argument("--stock", type=Path, default=ROOT / "data", help="path to stock data/")
    parser.add_argument("--scene", type=Path, default=FIELD, help="Living Veins RON to inspect")
    parser.add_argument("--checker", type=Path, help="built sim-cli geology-check example")
    parser.add_argument("--body-only", action="store_true", help="skip field and placement checks")
    parser.add_argument("--base-x", type=int, help="test a holdfast position without moving the source")
    args = parser.parse_args()
    if args.base_x is not None and (args.bake or args.body_only):
        parser.error("--base-x is for a read-only field audit")
    if not __debug__:
        parser.error("run without -O so all recipe checks are enabled")
    scene = args.scene.read_bytes().decode("utf-8")
    try:
        grid = selected_grid(scene, args.form)
        audit_body(grid)
        scene = checked_body(scene, grid, args.bake)
    except ValueError as error:
        parser.error(str(error))
    if args.body_only:
        print("Body only. Field, stock and reach checks skipped.")
    else:
        audit_field(scene, args.stock, args.base_x)
        physical_audit(scene, args.stock, args.checker, args.base_x)
    if args.bake:
        args.scene.write_bytes(scene.encode("utf-8"))


def audit_field(scene, stock, base_x=None):
    """Focused checks of authored coordinates. Engine placement is authoritative."""
    scene = re.sub(r"//.*", "", scene)
    data = re.sub(r"\s+", "", scene[:scene.index("unit_bodies")])

    def records(pattern):
        return [tuple(map(int, r)) for r in re.findall(pattern, data)]

    def rectangle(x, z, w, h):
        return (x - w, z - h, x + w, z + h)

    def overlaps(a, b):
        return all(a[i] < b[i+2] and b[i] < a[i+2] for i in (0, 1))

    sx, sy, sz, y = records(r"size:\((\d+),(\d+),(\d+)\),ground_level:(\d+)")[0]
    assert all(128 <= n <= 16384 and n % 16 == 0 for n in [sx, sy, sz])
    rx, ry, rz, reach = records(r"root:\((\d+),(\d+),(\d+)\),reach:(\d+)")[0]
    assert ry == y and 4 <= reach <= 1024
    ox, oz, cell, nx, nz = records(r"origin:\((\d+),(\d+)\),cell:(\d+),size:\((\d+),(\d+)\)")[0]
    packed = re.search(r'packed:"([0-9a-f]+)"', data)[1]
    assert len(packed) == 4 * nx * nz
    assert all(0 < int(packed[i:i+3], 16) < sy and packed[i+3] == "0" for i in range(0, len(packed), 4))
    forests = records(r"min:\((\d+),(\d+)\),max:\((\d+),(\d+)\),density:")
    bounds = list(forests)
    if "relief:[" in data:
        # Empty cells in an extended packed grid still support actors and ore.
        # Exclude every active node plus both sides of its interpolation span.
        try:
            from studio_cover import active_rectangles, field_of
        except ModuleNotFoundError:
            from scripts.studio_cover import active_rectangles, field_of
        field, _ = field_of(data)
        bounds.extend(active_rectangles(field, y))
    else:
        bounds.append((ox, oz, ox + cell * nx, oz + cell * nz))
    boxes = records(r"min:\((\d+),(\d+),(\d+)\),max:\((\d+),(\d+),(\d+)\)")
    ores = records(r"min:\((\d+),(\d+),(\d+)\),max:\((\d+),(\d+),(\d+)\),material:(\d+)")
    hills = [b for b in boxes if b[1] == y]
    assert len(hills) <= 16 and len(ores) + len(hills) == len(boxes)
    assert len(ores) <= 32 and len(forests) <= 16
    assert all(0 <= b[i] < b[i+3] <= size for b in boxes for i, size in enumerate((sx, sy, sz)))
    bounds.extend((x, z, u, v) for x, _, z, u, _, v in hills)

    def flat(box):
        assert box[0] > 0 and box[1] > 0 and box[2] < sx and box[3] < sz
        assert not any(overlaps(box, b) for b in bounds), box

    flat(rectangle(rx, rz, 1, 1))
    units = re.findall(r"kind:(\w+),allied:(true|false),at:\((\d+),(\d+),(\d+)\)", data)
    yaw = list(map(int, re.search(r"unit_yaws:\[([\d,]+)\]", data)[1].split(",")))
    assert len(yaw) == len(units) == 14 and units[0][:2] == ("Base", "true")
    actors, points = [], {}
    for i, (kind, side, x, py, z) in enumerate(units):
        x, z = int(x), int(z)
        assert y == int(py)
        if i == 0:
            if base_x is not None:
                x = base_x
            w, h = NX, NZ
        else:
            src = stock / "asset-studio/foundry" / kind / "body.json"
            body = json.loads(src.read_text(encoding="utf-8"))
            w, height, h = body["frames"][0]["size"]
            assert height * body["mm"] <= (sy - y) * 100
            w, h = [(n * body["mm"] + 199) // 200 for n in (w, h)]
        assert yaw[i] in (0, 2)
        box = rectangle(x, z, w, h)
        flat(box)
        assert not any(overlaps(box, b) for b in actors), (i, kind)
        actors.append(box)
        points[kind] = x, z
    gx, gz = points["GrebenStorage"]
    reserve = rectangle(gx, gz + 400, 176, 80)
    flat(reserve)
    assert not any(overlaps(reserve, b) for b in actors)
    kx, kz = points["KilFactoryT1"]
    lane = (kx - 520, kz - 64, kx - 160, kz + 64)
    flat(lane)
    assert not any(overlaps(lane, b) for b in actors)
    # Conservative design exclusions only. An envelope is neither a stock
    # estimate nor a source of face coordinates for a shaped deposit.
    rects = []
    for x, bottom, z, u, top, v, mat in ores:
        box = (x, z, u, v)
        assert mat in (17, 18, 19) and top == y
        flat(box)
        assert not any(overlaps(box, b) for b in actors + rects)
        rects.append(box)
    print(f"{len(units)} occupied areas, {len(hills)} hills, {len(ores)} disjoint ore envelopes",
          flush=True)


if __name__ == "__main__":
    main()
