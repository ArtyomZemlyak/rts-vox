"""Verify that sharing identical opening orders across sides preserves tables."""

import csv
import json
import os
import subprocess
import sys
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-meta-opening-counterfactuals-v1")
transfer, contact = corpus.transfer, corpus.contact
NEW = contact.LAB / "scoring/train_battle_meta_shared_sides_v1.exe"
WORKERS = {"old": transfer.WORKER, "new": NEW}
ASSETS = {"scorer": Path(__file__).resolve(), "worker_old": transfer.WORKER, "worker_new": NEW,
          "stock": transfer.STOCK, "policies": corpus.ASSETS["scorer"], "runner": transfer.ASSETS["runner"]}
OUTPUT = "meta-opening-shared-replay-index.json"
CHECKS = (("open", 20264731, False, "rules"), ("crossing", 20264732, True, "v18"))


def evaluate(case, policies):
    family, seed, mixed, opponent = case
    stats, files = {}, {}
    for mode, worker in WORKERS.items():
        path = Path(f"meta-shared-{family}-{seed}-{opponent}-{mode}.tsv")
        command = [str(worker), "--rollout-meta", str(policies["v18"]), str(policies[opponent]), str(path),
                   "-", str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
                   f"--meta-order-ticks={corpus.ORDER_TICKS}", f"--meta-family={family}", "--meta-action-table"]
        if mixed:
            command.append("--mixed-armies")
        with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              creationflags=subprocess.CREATE_NO_WINDOW) as child:
            try:
                stdout, stderr = child.communicate(timeout=900)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate()
                raise
            if child.returncode or stdout.strip() != f"META_ACTIONS 4 {len(corpus.ACTIONS)}":
                raise RuntimeError(f"{path.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
            cpu = contact.cpu_time(child)
        with path.open(newline="", encoding="utf-8") as file:
            rows = list(csv.DictReader(file, delimiter="\t"))
        assert len(rows) == 4 * len(corpus.ACTIONS)
        assert {r["side"] for r in rows} == set(transfer.SIDES)
        stats[mode] = dict(cpu_seconds=cpu, rows=len(rows), reuse=sum(int(r["reused"]) for r in rows))
        files[path.name] = transfer.digest(path)
    assert len(set(files.values())) == 1, (family, seed, files)
    print(f"Matched {family}-{seed}-{opponent} on {stats['old']['rows']} rows", flush=True)
    return dict(family=family, seed=seed, mixed=mixed, opponent=opponent, results=stats, tables=files)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening replay benchmark inputs differ from the request")
    policies = corpus.policies()
    cases = [evaluate(case, policies) for case in CHECKS]
    elapsed = {key: sum(c["results"][key]["cpu_seconds"] for c in cases) for key in WORKERS}
    summary = dict(tables=2 * len(cases), rows=sum(c["results"]["old"]["rows"] for c in cases), cpu=elapsed)
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary, cases=cases), indent=2) + "\n",
                            encoding="utf-8")
    print(json.dumps({"objective": elapsed["old"] - elapsed["new"], **summary}), flush=True)


if __name__ == "__main__":
    main()
