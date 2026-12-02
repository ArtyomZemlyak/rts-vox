import csv
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from statistics import mean
from time import perf_counter

root = Path(__file__).resolve().parents[1]
worker = root / 'scoring/train_battle_opening_terrain_routes_v1.exe'
control = root / 'close-opening/order-release-initial-reactive-v3.txt'
recovery = root / 'close-opening/opening-response-initial-v1.txt'
targets = root / 'meta-packs/targets.ron'
stock = root / 'meta-packs/opponent-stock-v1.ron'
terrain = root / 'approach-opening/terrain-terminal-retry-ridge-v1.txt'
cohort = root / 'terrain-route-evaluation-v1.json'
expected_hashes = {
    terrain: 'b9b80e50b1c6b97e918c03bd7c1ea9a6edf045c4773b06e012aa994d02705423',
    cohort: '6ec765103dbb15000ae85a5908a4b979c92c28d1c6b99baee4e3168991a7317a',
    worker: 'a90ae7447b31003cb81d2314f3dc7b5438801e941d0ba00993170472f661df29',
    control: 'c629a739a81cc9b87a27a63ea036e22007fa8dbefbb2fa01ffb0cef614cb5dbe',
    recovery: 'bcf005cf8f43d160e2cbc0afa1ee79986dfa16a9fa4ae178a8d381d2c2a6ce91',
    targets: '6b4d345dd3fef0c32590332a1ec7e39a7111a3ce6314a15e4dce7b5c4707a061',
    stock: '17fd5755388b1da91f9c8314ef3293a550092d44a5ae505d766280f521ce7a68',
}
for path, digest in expected_hashes.items():
    assert hashlib.sha256(path.read_bytes()).hexdigest() == digest, path

mode = json.loads(Path(sys.argv[1]).read_text(encoding='utf-8'))['mode']
assert mode in {'rules', 'control', 'candidate'}
scopes = json.loads(cohort.read_text(encoding='utf-8'))['scopes']
families = ('open', 'ridge', 'crossing', 'shield', 'spider')
opponents = {'rules': None, 'stock': stock}
model = Path('scored-model.ron').resolve()
source = targets.read_text(encoding='utf-8-sig')
if mode == 'rules':
    assert source.count('mode: Hybrid,') == 1
    source = source.replace('mode: Hybrid,', 'mode: Rules,', 1)
model.write_text(source, encoding='utf-8')

def points(rows):
    return mean((int(row['win']) + 1) / 2 for row in rows)

def read_rows(path, delimiter, expected):
    with path.open(newline='', encoding='utf-8') as file:
        rows = list(csv.DictReader(file, delimiter=delimiter))
    assert len(rows) == len(expected) and {(r['arena'], r['side']) for r in rows} == expected, path
    return rows

def write_rows(path, delimiter, rows):
    with Path(path).open('w', newline='', encoding='utf-8') as file:
        fields = dict.fromkeys(field for row in rows for field in row)
        writer = csv.DictWriter(file, fields, delimiter=delimiter)
        writer.writeheader()
        writer.writerows(rows)

all_rows, all_phases, details = [], [], {}
for scope in scopes:
    seed, opponent, deployment, family = (scope[name] for name in ('seed','opponent','deployment','family'))
    group = f'{opponent}-{family}-{seed}'
    report = Path(f'matches-{group}.csv').resolve()
    phases = Path(f'phases-{group}.tsv').resolve()
    horizon = '120' if deployment=='close' else '260'
    args = [str(report), str(seed), '1', horizon, deployment, '--family', family, '--mixed-armies']
    pack = opponents[opponent]
    if pack:
        args += ['--opponent-model', str(pack)]
    if mode == 'rules':
        command = ['--benchmark-formation', str(model), 'base', *args]
    else:
        command = [
            '--benchmark-plan-search', str(model), 'short', *args, '--phase-report', str(phases),
            '--opening-prefilter', str(control), '4', '--opening-pruned-retry',
            '--opening-pruned-retry-early', '--opening-pressure-lock', '--opening-salvo-screen',
            '--settle-blocked', '120', '--settle-on-abstention', '--settle-fired', '120',
            '--settle-contact-compare', '--replan', '100', '--replan-close-fire', '--contact-joint',
            '--compare-opening', '160', '--replan-finish', '620',
        ]
        command += ['--opening-brief', '--opening-pairs', '--opening-order-release', '--opening-terminal-retry', str(recovery), '2',
                    '--opening-terminal-settle', '240', '--opening-terminal-response']
        if deployment=='approach':
            command += ['--replan-lead', '1']
        command += ['--opening-terminal-adaptive', '--opening-terminal-stop-on-gain']
        if mode=='candidate':
            command += ['--opening-terrain-fallback', str(terrain), '2', '--opening-terrain-routes-only']
    started = perf_counter()
    with subprocess.Popen([str(worker), *command], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          text=True, env={**os.environ, 'RTS_ML_THREADS': '1'},
                          creationflags=subprocess.CREATE_NO_WINDOW) as process:
        try:
            stdout, stderr = process.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            raise
        if process.returncode:
            raise RuntimeError(f'{group}: {process.returncode} {stderr[-2000:]}')
        times = [wintypes.FILETIME() for _ in range(4)]
        get_times = ctypes.WinDLL('kernel32', use_last_error=True).GetProcessTimes
        get_times.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
        get_times.restype = wintypes.BOOL
        if not get_times(int(process._handle), *(ctypes.byref(t) for t in times)):
            raise ctypes.WinError(ctypes.get_last_error())
        cpu = sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 10_000_000
    prefix = 'generated' if deployment=='close' else 'approach'
    expected = {(f'{prefix}_{family}_{seed}_00', side) for side in ('Allied', 'Enemy')}
    rows = read_rows(report, ',', expected)
    all_rows.extend(dict(r, opponent=opponent, family=family, seed=seed, deployment=deployment, terrain_eligible=int(r['side'] in scope['eligible'])) for r in rows)
    metrics = {'points': points(rows), 'elapsed_seconds': perf_counter() - started, 'cpu_seconds': cpu}
    if mode != 'rules':
        assert stdout.split()[0:2] == ['SEARCH_MATCHES', '2'], stdout[-300:]
        entries = read_rows(phases, '\t', expected)
        all_phases.extend(dict(r, opponent=opponent, family=family, seed=seed, deployment=deployment) for r in entries)
        for key in ('opening_terminal_delayed', 'opening_terminal_checked',
                    'opening_terminal_equivalent', 'opening_terminal_used'):
            metrics[key] = sum(int(row.get(key, 0)) for row in entries)
    details[group] = metrics

write_rows('battle-results.csv', ',', all_rows)
if all_phases:
    write_rows('phases.tsv', '\t', all_phases)
by_family = {name: points(row for row in all_rows if row['family'] == name) for name in families}
by_opponent = {name: points(row for row in all_rows if row['opponent'] == name) for name in opponents}
average = points(all_rows)
print(json.dumps(dict(mean_match_points=average, families=by_family, opponents=by_opponent,
                      deployments={d: points(row for row in all_rows if row['deployment']==d) for d in ('close','approach')}, details=details, suite_score=.9*min(by_family.values())+.1*average), allow_nan=False))


