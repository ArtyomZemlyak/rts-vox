"""Measure same-result forecast reuse across multiple RTS Vox weight files."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-forecast-early-stop-v1")
contact = early.contact
WORKER = contact.LAB / "scoring/train_battle_contact_batch_v1.exe"
ASSETS = {**early.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "early": Path(early.__file__).resolve()}
SCOPES = (("open", 20262961, "close", True, "rules", False),
          ("open", 20262961, "close", True, "v18", False),
          ("shield", 20262964, "close", False, "rules", True),
          ("ridge", 20262968, "approach", False, "rules", True),
          ("spider", 20262970, "approach", False, "v18", False))


def load_rows(path, batched, expected):
    result = {}
    with path.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            policy = int(row.pop("policy")) if batched else expected
            key = policy, row["side"]
            assert key not in result
            result[key] = row
    return result


def evaluate(scope, weights, reverse, *, worker=WORKER, threads=1, limit=2, extra_flags=()):
    family, seed, deployment, mixed, opponent, stop = scope
    stem = f"{family}-{seed}-{opponent}"
    arguments = ["--family", family, "--after-first-shot", "--expanded-menu", "--contact-context",
                 "--forecast-ticks=160", f"--forecast-limit={limit}", "--forecast-stats", *extra_flags]
    if mixed:
        arguments.append("--mixed-armies")
    if opponent == "v18":
        arguments.append("--self-play")
    if stop:
        arguments.append("--forecast-stop-gain=24")

    def run(name, arms, batched, index=0):
        path = Path(f"{name}-{stem}.tsv")
        cmd = [str(worker), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, *arguments, *[f"--weights={weight}" for weight in arms]]
        if batched:
            cmd.append("--forecast-batch")
        stdout, cpu = contact.run_worker(cmd, name, threads=threads)
        assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * len(arms)}"
        return load_rows(path, batched, index), cpu

    def separate():
        cpu = 0
        rows = {}
        for index, weight in enumerate(weights):
            data, spent = run(f"separate-{index}", (weight,), False, index)
            rows.update(data)
            cpu += spent
        return rows, cpu

    if reverse:
        batch, batch_cpu = run("batch", weights, True)
        ordinary, separate_cpu = separate()
    else:
        ordinary, separate_cpu = separate()
        batch, batch_cpu = run("batch", weights, True)
    assert len(ordinary) == len(batch) == 2 * len(weights)
    assert ordinary == batch, (stem, [key for key, row in ordinary.items() if batch.get(key) != row])
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, early_stop=stop,
                  rows=len(batch), separate_cpu_seconds=separate_cpu, batch_cpu_seconds=batch_cpu)
    if extra_flags:
        result["extra_flags"] = extra_flags
        result["logical_extended_branches"] = sum(int(row.get("forecast_extended", 0)) for row in batch.values())
    Path(f"batch-result-{stem}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {stem} separate={separate_cpu:.2f} batch={batch_cpu:.2f}", flush=True)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt").resolve()
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + early.compare.export.EXTRA)), encoding="ascii")
    weights = (zero, early.budget.STATIC, early.GATED)
    cases = [evaluate(scope, weights, reverse=bool(index % 2)) for index, scope in enumerate(SCOPES)]
    separate = sum(case["separate_cpu_seconds"] for case in cases)
    batch = sum(case["batch_cpu_seconds"] for case in cases)
    report = dict(checked_rows=sum(case["rows"] for case in cases), separate_cpu_seconds=separate,
                  batch_cpu_seconds=batch, speed_ratio=separate / batch)
    Path("forecast-batch-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
