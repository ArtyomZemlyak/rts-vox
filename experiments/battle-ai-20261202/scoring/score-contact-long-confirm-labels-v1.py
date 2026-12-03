"""Replay selected late orders for comparison to continued play at 480 ticks."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
repair = import_module("score-contact-slate-repair-labels-v1")
paired, contact = repair.paired, repair.contact
LAB = contact.LAB
BASE, SIDES = repair.BASE, repair.SIDES
MARGIN = repair.forecast.trajectory.HEURISTIC_MARGIN
CHECKPOINTS = (160, 320, 400, 480, 4294967295)
OUTPUT = "contact-long-confirm-labels-index.json"


@dataclass(frozen=True)
class Corpus:
    directory: str
    index: str
    slots: tuple

    @property
    def path(self):
        return LAB / "runs" / self.directory / "nodes/node_0" / self.index

    def table(self, case):
        default = f"forecast-slate-batch-{case['family']}-{case['seed']}-{case['opponent']}.tsv"
        return self.path.parent / case.get("table", default)


CORPORA = {
    "replication": Corpus("rts-vox-slate-replication-v1", "contact-slate-replication-index.json", (3,)),
    "near-tie": Corpus("rts-vox-contact-near-tie-transfer-v1", "contact-near-tie-transfer-index.json", (5,)),
    "repair": Corpus("rts-vox-slate-repair-xfer-v1", "contact-slate-repair-transfer-index.json", (3, 4)),
}
ASSETS = {"scorer": Path(__file__).resolve(), "worker": repair.WORKER, "stock": contact.MODEL,
          **{key: source.path for key, source in CORPORA.items()}}


def jobs():
    seen = set()
    for key, corpus in CORPORA.items():
        cases = json.loads(corpus.path.read_bytes())["cases"]
        seeds = {c["seed"] for c in cases}
        assert not (seeds & seen)
        seen.update(seeds)
        for case in cases:
            path = corpus.table(case)
            digest = paired.digest(path)
            if "sha256" in case and digest != case["sha256"]:
                raise ValueError(f"Native source hash differs for {path}")
            with path.open(newline="", encoding="utf-8") as file:
                rows = {(row["side"], int(row["policy"])): row for row in csv.DictReader(file, delimiter="\t")}
            candidates = {}
            for side in SIDES:
                for slot in corpus.slots:
                    old = rows[side, slot]
                    action = tuple(json.loads(old["action"]))
                    if action != BASE and int(old["forecast_extended"]) > 0:
                        choices = candidates.setdefault(side, {})
                        g = choices.setdefault(action, dict(slots=[], win=int(old["win"]), score=float(old["score"])))
                        assert (g["win"], g["score"]) == (int(old["win"]), float(old["score"]))
                        g["slots"].append(slot)
            if candidates:
                yield key, case, rows, candidates, digest


def trial_choice(control, move):
    root_done = min(control[3:5]) == 0
    branch_done = min(move[3:5]) == 0
    if root_done and branch_done:
        return move[0] >= control[0]
    if (root_done and control[0] == -1) or (branch_done and move[0] == 1):
        return True
    if (root_done and control[0] == 1) or (branch_done and move[0] == -1):
        return False
    return round(move[-1] - control[-1], 6) >= MARGIN


def read(path):
    states = {side: {} for side in SIDES}
    with path.open(newline="", encoding="utf-8") as file:
        for raw in csv.DictReader(file, delimiter="\t"):
            side = raw["side"]
            action = tuple(json.loads(raw["action"]))
            row = dict(tick=int(raw["tick"]), trace=json.loads(raw["trajectory"]),
                       exchange=json.loads(raw["exchange"]), win=int(raw["win"]), score=float(raw["score"]))
            assert action not in states[side] and len(row["trace"]) == len(row["exchange"]) == len(CHECKPOINTS)
            assert all(len(frame) == 8 for frame in row["trace"]) and all(len(frame) == 12 for frame in row["exchange"])
            assert row["trace"][-1][0] == row["win"] and row["trace"][-1][-1] == row["score"]
            states[side][action] = row
    assert all(BASE in orders for orders in states.values())
    return states


def replay(job):
    cohort, case, original, candidates, digest = job
    family, seed, deployment, opponent = paired.case_key(case)
    name = f"long-confirm-{family}-{seed}-{opponent}"
    path = Path(f"{name}.tsv")
    keys = ":".join(";".join(",".join(map(str, a)) for a in sorted(candidates.get(side, {}))) for side in SIDES)
    command = [str(repair.WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--label-paired-moves", f"--label-contact-orders={keys}",
               f"--preview-checkpoints={','.join(map(str, CHECKPOINTS))}", "--preview-exchange"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = contact.run_worker(command, name, threads=2)
    recorded = read(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, recorded.values()))}"
    rows = []
    for side, orders in recorded.items():
        old = original[side, 0]
        base = orders[BASE]
        assert (base["tick"], base["win"], base["score"]) == (int(old["tick"]), int(old["win"]), float(old["score"]))
        assert set(orders) == {BASE, *candidates.get(side, {})}
        for action, expected in candidates.get(side, {}).items():
            end = orders[action]
            assert (end["tick"], end["win"], end["score"]) == (base["tick"], expected["win"], expected["score"])
            short = end["trace"][0][-1] - base["trace"][0][-1]
            long = end["trace"][1][-1] - base["trace"][1][-1]
            assert -MARGIN <= round(short, 6) < MARGIN and round(long, 6) >= MARGIN, (seed, side, action, short, long)
            live = all(min(r["trace"][1][3:5]) > 0 for r in (base, end))
            keep = not live or trial_choice(base["trace"][3], end["trace"][3])
            rows.append(dict(side=side, action=action, slots=expected["slots"], eligible=live, base=base["win"],
                             old=end["win"], confirmed=end["win"] if keep else base["win"], guarded=not keep))
    print(f"Completed {name} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(cohort=cohort, family=family, seed=seed, deployment=deployment, mixed=case["mixed"], opponent=opponent,
                cpu_seconds=elapsed, source_sha256=digest, table=path.name, sha256=paired.digest(path), states=rows)


def summarize(cases):
    rows = [r for case in cases for r in case["states"]]
    eligible = [row for row in rows if row["eligible"]]
    return dict(nominated=len(rows), eligible=len(eligible), vetoed=sum(r["guarded"] for r in eligible),
                improved=sum(r["confirmed"] > r["old"] for r in eligible),
                harmed=sum(r["confirmed"] < r["old"] for r in eligible),
                points={k: mean((row[k] + 1) / 2 for row in rows) for k in ("old", "confirmed")})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast labels differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(replay, jobs()))
    overall = summarize(cases)
    output = dict(assets=frozen, checkpoints=CHECKPOINTS, overall=overall,
                  cohorts={name: summarize([c for c in cases if c["cohort"] == name]) for name in CORPORA},
                  cpu_seconds=sum(c["cpu_seconds"] for c in cases), cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["confirmed"], **overall}), flush=True)


if __name__ == "__main__":
    main()
