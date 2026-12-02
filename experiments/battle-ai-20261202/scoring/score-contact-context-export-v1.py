"""Join observations at the contact deadline to already measured match outcomes."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_context_v1.exe"
INDICES = {cohort: contact.LAB / f"runs/rts-vox-contact-phase-{cohort}-v1/nodes/node_0/late-contact-index.json"
           for cohort in ("a", "b")}
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"],
          "moves": contact.ASSETS["moves"], **INDICES}
EXTRA = 23


def key(row):
    return row["arena"], row["side"], int(row["tick"]), tuple(json.loads(row["action"]))


def join(case, directory):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    source = directory / case["table"]
    assert hashlib.sha256(source.read_bytes()).hexdigest() == case["sha256"]
    observed = Path(f"context-{source.name}")
    args = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(observed), str(seed), "1",
            deployment, "--family", family, "--after-first-shot", "--preview-ticks=1", "--contact-context"]
    if case["mixed"]:
        args.append("--mixed-armies")
    if opponent == "v18":
        args.append("--self-play")
    stdout, cpu = contact.run_worker(args, observed.stem)
    with observed.open(newline="", encoding="utf-8") as file:
        fields = {}
        for row in csv.DictReader(file, delimiter="\t"):
            identity = key(row)
            values = json.loads(row["context"])
            assert identity not in fields and len(values) == EXTRA
            assert all(type(v) is int and abs(v) <= contact.FEATURE_SCALE for v in values)
            fields[identity] = json.loads(row["features"]), values
    output = Path(f"joined-{source.name}")
    rows = 0
    with source.open(newline="", encoding="utf-8") as original, output.open("w", newline="", encoding="utf-8") as joined:
        reader = csv.DictReader(original, delimiter="\t")
        writer = csv.DictWriter(joined, fieldnames=reader.fieldnames, delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in reader:
            base, context = fields.pop(key(row))
            assert base == json.loads(row["features"])
            row["features"] = json.dumps(base + context)
            writer.writerow(row)
            rows += 1
    assert not fields and stdout.strip() == f"ADAPTIVE_CONTACT 2 {rows}"
    print(f"Completed {observed.stem} rows={rows} cpu_seconds={cpu:.3f}", flush=True)
    return dict(case, table=output.name, sha256=hashlib.sha256(output.read_bytes()).hexdigest(),
                original_sha256=case["sha256"], context_cpu_seconds=cpu)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    total = dict(states=0, alternatives=0, feature_count=contact.FEATURE_COUNT + EXTRA, cpu_seconds=0.0)
    for cohort, source in INDICES.items():
        data = json.loads(source.read_bytes())
        cases = [join(case, source.parent) for case in data["cases"]]
        report = dict(data, cases=cases, feature_count=total["feature_count"], source_sha256=request[cohort])
        Path(f"context-index-{cohort}.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        total["states"] += data["states"]
        total["alternatives"] += data["alternatives"]
        total["cpu_seconds"] += sum(case["context_cpu_seconds"] for case in cases)
    Path("context-index.json").write_text(json.dumps(total, indent=2), encoding="utf-8")
    print(json.dumps(total), flush=True)


if __name__ == "__main__":
    main()
