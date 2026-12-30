"""Opt a dry Studio map into the physical massif profile.

Only the optional rockbed record changes. The horizontal footprints, crest
heights and rock/soil membership are native invariants of massif mode.
For safety the CLI rejects overlap between authored blocks and hills.
"""
import argparse
from pathlib import Path
import re


BED = re.compile(r'\brockbed\s*:\s*Some\s*\(\s*\(\s*seed\s*:\s*(\d+)\s*'
                 r'(?:,\s*massifs\s*:\s*(?:false|true)\s*)?,?\s*\)\s*\)')
BOX = re.compile(r'min:\((\d+),(\d+),(\d+)\),max:\((\d+),(\d+),(\d+)\)')


def boxes(data, field):
    found = re.search(r'\b' + field + r':\[([^\]]*)\]', data)
    if not found and field + ':' in data:
        raise ValueError('unsupported list ' + field)
    body = found[1] if found else ''
    boxes = [tuple(map(int, m)) for m in BOX.findall(body)]
    if len(boxes) != body.count('min:') or (not boxes and body):
        raise ValueError('expected canonical min/max ' + field)
    return [(x, z, u, v) for x, _, z, u, _, v in boxes]


def convert(ron, seed=None):
    data = re.sub(r'\s+', '', re.sub(r'//.*', '', ron))
    hills = boxes(data, 'mounds')
    if not hills or 'procedural_relief:false' not in data:
        raise ValueError('expected authored mound layout')
    if re.search(r'\b(?:strata|roads|canyons|zones|rails):(?!(?:None|\[\]))', data):
        raise ValueError('competing terrain requires a separate placement audit')
    for box in boxes(data, 'blocks') + boxes(data, 'initial_debris'):
        for hill in hills:
            if all(box[j] < hill[j+2] and hill[j] < box[j+2] for j in (0, 1)):
                raise ValueError(f'block {box} overlaps hill {hill}')
    found = list(BED.finditer(ron))
    if len(found) == 1 and len(BED.findall(data)) == 1:
        start, end = found[0].span()
        if seed is None:
            seed = int(found[0][1])
        suffix = ''
    elif 'rockbed:' not in data and seed is not None:
        match = re.search(r'\bmounds\s*:\s*\[', ron)
        if not match or '//' in ron[ron.rfind('\n', 0, match.start())+1:match.start()]:
            raise ValueError('missing canonical mound record')
        start = end = match.start()
        suffix = ', '
    else:
        raise ValueError('expected one rockbed, or an explicit --seed for a new bed')
    if not 0 <= seed <= 0xffff_ffff:
        raise ValueError('expected a u32 seed')
    return ron[:start] + f'rockbed:Some((seed:{seed},massifs:true))' + suffix + ron[end:]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('source', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--seed', type=int)
    args = p.parse_args()
    out = convert(args.source.read_bytes().decode('utf8'), args.seed)
    with args.output.open('xb') as f:
        f.write(out.encode('utf8'))


if __name__ == '__main__':
    main()
