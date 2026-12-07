#!/usr/bin/env python3
"""
Two-Stage Universal INT8 Locomotion Training Pipeline (Zero Reinvented Wheels):
  1. Stage A — PyTorch Quantization-Aware Training (QAT with bit-exact INT8 SCReLU forward
     + Straight-Through Estimator + AdamW + CosineAnnealingLR) on simulator oracle trajectories.
  2. Stage B — Nikolaus Hansen's canonical `pycma` (`cma.CMAEvolutionStrategy` with `CMA_diagonal`
     sep-CMA-ES) closed-loop fine-tuning directly against the persistent Rust `Motion::step`
     fixed-point rollout server across 2/4/8-legged walkers, rough terrain, limb-loss, and shoves.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import cma
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
import ml_lab_events as lab
from train_walking_v5 import checkpoint_staging, read_eval_reply, watch_environment, watch_interval

LEG_IN, LEG_HID, LEG_EMB = 12, 16, 8
MOTOR_IN, MOTOR_HID, MOTOR_OUT = 24, 20, 6
FOOT_IN, FOOT_HID, FOOT_OUT = 16, 16, 1
LIMP_HULL_IN, LIMP_HULL_HID, LIMP_HULL_OUT = 24, 16, 4
LIMP_LEG_IN, LIMP_LEG_HID, LIMP_LEG_OUT = 24, 16, 3


# ---------------------------------------------------------------------------
# Bit-exact Rust INT8 SCReLU + QAT Straight-Through Estimators in PyTorch
# ---------------------------------------------------------------------------
def ste_round_clamp(x: torch.Tensor, lo: float, hi: float) -> torch.Tensor:
    q = torch.clamp(torch.round(x), lo, hi)
    return x + (q - x).detach()


def ste_rshift(x: torch.Tensor, bits: int) -> torch.Tensor:
    scale = float(1 << bits)
    v = x / scale
    # Two's complement arithmetic `>> bits` on integers equals `floor(x / 2^bits)`!
    q = torch.floor(v)
    return v + (q - v).detach()


def ste_clamp_leaky(x: torch.Tensor, lo: float, hi: float, leak: float = 0.02) -> torch.Tensor:
    hard = torch.clamp(x, lo, hi)
    soft = torch.where(x < lo, lo + leak * (x - lo), torch.where(x > hi, hi + leak * (x - hi), x))
    return soft + (hard - soft).detach()


def ste_trunc_div(num: torch.Tensor, den: torch.Tensor) -> torch.Tensor:
    v = num / den.clamp(min=1.0)
    # Rust integer `/` truncates toward zero!
    q = torch.clamp(torch.trunc(v), -127.0, 127.0)
    return v + (q - v).detach()


class QatLinear(nn.Module):
    def __init__(self, in_features: int, out_features: int, mode: str) -> None:
        super().__init__()
        self.in_features = in_features
        self.out_features = out_features
        self.mode = mode  # "screlu" | "linear_i8" | "raw_rshift6"
        self.weight = nn.Parameter(torch.empty(out_features, in_features))
        self.bias = nn.Parameter(torch.zeros(out_features))
        self.reset_parameters()

    def reset_parameters(self) -> None:
        if self.mode == "screlu":
            std = max(10.0, min(28.0, 88.0 / (self.in_features ** 0.5)))
            nn.init.normal_(self.weight, mean=0.0, std=std)
            with torch.no_grad():
                self.weight.clamp_(-96.0, 96.0)
                self.bias.fill_(38.0)
        else:
            nn.init.normal_(self.weight, mean=0.0, std=6.0)
            with torch.no_grad():
                self.weight.clamp_(-48.0, 48.0)
                self.bias.zero_()

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        w_q = ste_round_clamp(self.weight, -127.0, 127.0)
        b_q = ste_round_clamp(self.bias, -2048.0, 2048.0)
        acc = F.linear(x, w_q, b_q * 64.0)
        shifted = ste_rshift(acc, 6)
        if self.mode == "screlu":
            z = ste_clamp_leaky(shifted, 0.0, 127.0)
            sq = z * z
            return ste_rshift(sq, 7)
        if self.mode == "linear_i8":
            return ste_clamp_leaky(shifted, -127.0, 127.0)
        return ste_clamp_leaky(shifted, -256.0, 256.0)


class WalkingMlQatNet(nn.Module):
    def __init__(self) -> None:
        super().__init__()
        self.leg_l1 = QatLinear(LEG_IN, LEG_HID, "screlu")
        self.leg_l2 = QatLinear(LEG_HID, LEG_EMB, "linear_i8")
        nn.init.normal_(self.leg_l2.weight, mean=0.0, std=14.0)

        self.motor_l1 = QatLinear(MOTOR_IN, MOTOR_HID, "screlu")
        self.motor_l2 = QatLinear(MOTOR_HID, MOTOR_OUT, "linear_i8")

        self.foot_l1 = QatLinear(FOOT_IN, FOOT_HID, "screlu")
        self.foot_l2 = QatLinear(FOOT_HID, FOOT_OUT, "raw_rshift6")

        self.limp_hull_l1 = QatLinear(LIMP_HULL_IN, LIMP_HULL_HID, "screlu")
        self.limp_hull_l2 = QatLinear(LIMP_HULL_HID, LIMP_HULL_OUT, "linear_i8")

        self.limp_leg_l1 = QatLinear(LIMP_LEG_IN, LIMP_LEG_HID, "screlu")
        self.limp_leg_l2 = QatLinear(LIMP_LEG_HID, LIMP_LEG_OUT, "linear_i8")

    def encode_legs(
        self, leg_feats: torch.Tensor, leg_present: torch.Tensor, leg_ready: torch.Tensor
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        # leg_feats: [B, L, 12], leg_present: [B, L], leg_ready: [B, L]
        emb = self.leg_l2(self.leg_l1(leg_feats))  # [B, L, 8]
        emb_masked = emb * leg_present.unsqueeze(-1)
        total = leg_present.sum(dim=1, keepdim=True).clamp(min=1.0)
        z_all = ste_trunc_div(emb_masked.sum(dim=1), total)

        emb_ready = emb * leg_ready.unsqueeze(-1)
        ready_cnt = leg_ready.sum(dim=1, keepdim=True)
        z_sup_raw = ste_trunc_div(emb_ready.sum(dim=1), ready_cnt.clamp(min=1.0))
        z_sup = torch.where(ready_cnt > 0.5, z_sup_raw, torch.zeros_like(z_sup_raw))
        return emb, z_all, z_sup

    def forward_motor(
        self,
        leg_feats: torch.Tensor,
        leg_present: torch.Tensor,
        leg_ready: torch.Tensor,
        balance: torch.Tensor,
        tail: torch.Tensor,
    ) -> torch.Tensor:
        _, z_all, _ = self.encode_legs(leg_feats, leg_present, leg_ready)
        x = torch.cat([z_all, balance, tail], dim=-1)
        xm = x.clone()
        for idx in (11, 13, 18, 19, 21, 22):
            xm[:, idx] = -xm[:, idx]
        a = self.motor_l2(self.motor_l1(x))
        b = self.motor_l2(self.motor_l1(xm))
        even = ste_trunc_div(a + b, torch.full_like(a, 2.0))
        odd = ste_trunc_div(a - b, torch.full_like(a, 2.0))
        return torch.stack([even[:, 0], even[:, 1], odd[:, 2], even[:, 3], even[:, 4], even[:, 5]], dim=-1)

    def forward_foot(self, foot_x: torch.Tensor) -> torch.Tensor:
        return self.foot_l2(self.foot_l1(foot_x)).squeeze(-1)

    def forward_limp(
        self,
        leg_feats: torch.Tensor,
        leg_present: torch.Tensor,
        leg_ready: torch.Tensor,
        leg_side: torch.Tensor,
        quad_up_du: torch.Tensor,
        balance: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor]:
        emb, z_all, z_sup = self.encode_legs(leg_feats, leg_present, leg_ready)
        hull_in = torch.cat([z_all, z_sup[:, 0:2], quad_up_du, balance], dim=-1)
        hull_in_m = hull_in.clone()
        for idx in (11, 13, 15, 19, 21):
            hull_in_m[:, idx] = -hull_in_m[:, idx]
        ha = self.limp_hull_l2(self.limp_hull_l1(hull_in))
        hb = self.limp_hull_l2(self.limp_hull_l1(hull_in_m))
        heven = ste_trunc_div(ha + hb, torch.full_like(ha, 2.0))
        hodd = ste_trunc_div(ha - hb, torch.full_like(ha, 2.0))
        hull_out = torch.stack([heven[:, 0], heven[:, 1], hodd[:, 2], heven[:, 3]], dim=-1)

        B, L, _ = emb.shape
        z_sup02 = z_sup[:, 0:2].unsqueeze(1).expand(B, L, 2)
        quad_exp = quad_up_du[:, 0:2].unsqueeze(1).expand(B, L, 2).clone()
        z_sup26 = z_sup[:, 2:6].unsqueeze(1).expand(B, L, 4)
        bal_exp = balance.unsqueeze(1).expand(B, L, 8).clone()
        leg_in = torch.cat([emb, z_sup02, quad_exp, z_sup26, bal_exp], dim=-1).clone()
        for idx in (11, 19, 21):
            leg_in[:, :, idx] = leg_in[:, :, idx] * leg_side
        leg_out = self.limp_leg_l2(self.limp_leg_l1(leg_in))
        return hull_out, leg_out

    def export_quantized_genome(self, scalars: list[int]) -> list[int]:
        vals = list(scalars)
        for layer in [
            self.leg_l1,
            self.leg_l2,
            self.motor_l1,
            self.motor_l2,
            self.foot_l1,
            self.foot_l2,
            self.limp_hull_l1,
            self.limp_hull_l2,
            self.limp_leg_l1,
            self.limp_leg_l2,
        ]:
            w = torch.clamp(torch.round(layer.weight.detach()), -127, 127).to(torch.int32).flatten().tolist()
            b = torch.clamp(torch.round(layer.bias.detach()), -2048, 2048).to(torch.int32).flatten().tolist()
            vals.extend(w)
            vals.extend(b)
        assert len(vals) == 2185, f"Expected 2185 genome ints, got {len(vals)}"
        return vals

    def load_quantized_genome(self, vals: list[int]) -> list[int]:
        assert len(vals) == 2185
        scalars = list(vals[:7])
        cur = 7
        with torch.no_grad():
            for layer in [
                self.leg_l1,
                self.leg_l2,
                self.motor_l1,
                self.motor_l2,
                self.foot_l1,
                self.foot_l2,
                self.limp_hull_l1,
                self.limp_hull_l2,
                self.limp_leg_l1,
                self.limp_leg_l2,
            ]:
                w_n = layer.out_features * layer.in_features
                b_n = layer.out_features
                w_t = torch.tensor(vals[cur : cur + w_n], dtype=torch.float32).view(
                    layer.out_features, layer.in_features
                )
                cur += w_n
                b_t = torch.tensor(vals[cur : cur + b_n], dtype=torch.float32)
                cur += b_n
                layer.weight.copy_(w_t)
                layer.bias.copy_(b_t)
        assert cur == 2185
        return scalars


# ---------------------------------------------------------------------------
# Parse Rust `--dump-oracle` TSV into padded batch tensors (`MAX_LEGS = 8`)
# ---------------------------------------------------------------------------
MAX_LEGS = 8


def load_oracle_dataset(tsv_path: Path) -> dict[str, torch.Tensor]:
    m_lf, m_lp, m_lr, m_bal, m_tail, m_tgt, m_w = [], [], [], [], [], [], []
    l_lf, l_lp, l_lh, l_lr, l_side, l_qud, l_bal, l_htgt, l_ltgt, l_w = (
        [],
        [],
        [],
        [],
        [],
        [],
        [],
        [],
        [],
        [],
    )
    f_x, f_tgt = [], []

    with tsv_path.open("r", encoding="utf-8") as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            kind = parts[0]
            if kind == "MOTOR":
                n_legs = int(parts[1])
                raw_legs = [
                    [float(v) for v in seg.split(",")]
                    for seg in parts[2].split(";")
                    if seg
                ]
                raw_ready = [float(v) for v in parts[3].split(",")]
                bal = [float(v) for v in parts[4].split(",")]
                tail = [float(v) for v in parts[5].split(",")]
                tgt = [float(v) for v in parts[6].split(",")]
                adv_w = float(parts[7]) if len(parts) > 7 else 1.0

                lf = np.zeros((MAX_LEGS, LEG_IN), dtype=np.float32)
                lp = np.zeros((MAX_LEGS,), dtype=np.float32)
                lr = np.zeros((MAX_LEGS,), dtype=np.float32)
                for i in range(n_legs):
                    lf[i] = raw_legs[i]
                    lp[i] = 1.0
                    lr[i] = raw_ready[i]
                m_lf.append(lf)
                m_lp.append(lp)
                m_lr.append(lr)
                m_bal.append(bal)
                m_tail.append(tail)
                m_tgt.append(tgt)
                m_w.append(adv_w)

            elif kind == "LIMP":
                n_legs = int(parts[1])
                raw_legs = [
                    [float(v) for v in seg.split(",")]
                    for seg in parts[2].split(";")
                    if seg
                ]
                raw_hlth = [float(v) for v in parts[3].split(",")]
                raw_ready = [float(v) for v in parts[4].split(",")]
                raw_side = [float(v) for v in parts[5].split(",")]
                qud = [float(v) for v in parts[6].split(",")]
                bal = [float(v) for v in parts[7].split(",")]
                htgt = [float(v) for v in parts[8].split(",")]
                raw_ltgt = [
                    [float(v) for v in seg.split(",")]
                    for seg in parts[9].split(";")
                    if seg
                ]
                adv_w = float(parts[10]) if len(parts) > 10 else 1.0

                lf = np.zeros((MAX_LEGS, LEG_IN), dtype=np.float32)
                lp = np.zeros((MAX_LEGS,), dtype=np.float32)
                lh = np.zeros((MAX_LEGS,), dtype=np.float32)
                lr = np.zeros((MAX_LEGS,), dtype=np.float32)
                ls = np.ones((MAX_LEGS,), dtype=np.float32)
                lt = np.zeros((MAX_LEGS, LIMP_LEG_OUT), dtype=np.float32)
                for i in range(n_legs):
                    lf[i] = raw_legs[i]
                    lp[i] = 1.0
                    lh[i] = raw_hlth[i]
                    lr[i] = raw_ready[i]
                    ls[i] = raw_side[i]
                    lt[i] = raw_ltgt[i]
                l_lf.append(lf)
                l_lp.append(lp)
                l_lh.append(lh)
                l_lr.append(lr)
                l_side.append(ls)
                l_qud.append(qud)
                l_bal.append(bal)
                l_htgt.append(htgt)
                l_ltgt.append(lt)
                l_w.append(adv_w)

            elif kind == "FOOT":
                f_x.append([float(v) for v in parts[1].split(",")])
                f_tgt.append(float(parts[2]))

    return {
        "m_lf": torch.tensor(np.array(m_lf), dtype=torch.float32),
        "m_lp": torch.tensor(np.array(m_lp), dtype=torch.float32),
        "m_lr": torch.tensor(np.array(m_lr), dtype=torch.float32),
        "m_bal": torch.tensor(np.array(m_bal), dtype=torch.float32),
        "m_tail": torch.tensor(np.array(m_tail), dtype=torch.float32),
        "m_tgt": torch.tensor(np.array(m_tgt), dtype=torch.float32),
        "m_w": torch.tensor(np.array(m_w), dtype=torch.float32),
        "l_lf": torch.tensor(np.array(l_lf), dtype=torch.float32),
        "l_lp": torch.tensor(np.array(l_lp), dtype=torch.float32),
        "l_lh": torch.tensor(np.array(l_lh), dtype=torch.float32),
        "l_lr": torch.tensor(np.array(l_lr), dtype=torch.float32),
        "l_side": torch.tensor(np.array(l_side), dtype=torch.float32),
        "l_qud": torch.tensor(np.array(l_qud), dtype=torch.float32),
        "l_bal": torch.tensor(np.array(l_bal), dtype=torch.float32),
        "l_htgt": torch.tensor(np.array(l_htgt), dtype=torch.float32),
        "l_ltgt": torch.tensor(np.array(l_ltgt), dtype=torch.float32),
        "l_w": torch.tensor(np.array(l_w), dtype=torch.float32),
        "f_x": torch.tensor(np.array(f_x), dtype=torch.float32),
        "f_tgt": torch.tensor(np.array(f_tgt), dtype=torch.float32),
    }


# ---------------------------------------------------------------------------
# Persistent Rust Evaluator Client (`train_walking_ml.exe --serve`)
# ---------------------------------------------------------------------------
class RustSimServer:
    def __init__(self, bin_path: Path, threads: int, env=None, *, engine_courses=False) -> None:
        configured = (os.environ if env is None else env).get("RTS_ML_ATTEMPT_DIR")
        self.attempt_directory = Path(configured).resolve() if configured else None
        self.engine_courses = engine_courses
        self.course_metrics = engine_courses and lab.run_directory() is not None
        self.last_courses = []
        arguments = [str(bin_path), "--serve", "--threads", str(threads)]
        if engine_courses:
            arguments.append("--engine-courses")
        if self.course_metrics:
            arguments.append("--engine-course-metrics")
        self.proc = subprocess.Popen(
            arguments,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=env,
            text=True,
            encoding="utf-8",
            bufsize=1,
        )

    def baseline(self) -> tuple[float, float, float, float]:
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write("BASELINE\n")
        self.proc.stdin.flush()
        vals = [float(x) for x in self.proc.stdout.readline().strip().split()]
        return vals[0], vals[1], vals[2], vals[3]

    def eval_batch(
        self, mode: str, genomes: list[list[int]], stage: str = "arena", step: int = 2,
    ) -> list[float]:
        assert self.proc.stdin and self.proc.stdout
        candidates = [" ".join(str(v) for v in genome) for genome in genomes]
        self.last_courses = [[] for _ in genomes]
        flat = " ".join(candidates)
        self.proc.stdin.write(f"EVAL_BATCH {mode} {len(genomes)} {flat}\n")
        self.proc.stdin.flush()
        line = read_eval_reply(self.proc.stdout, self.attempt_directory, stage, step, candidates,
                               scored=self.engine_courses, split=mode if self.engine_courses else None,
                               course_scores=self.last_courses)
        return [float(x) for x in line.split()]

    def load_ron(self, in_path: Path) -> list[int]:
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(f"LOAD_RON {in_path}\n")
        self.proc.stdin.flush()
        return [int(x) for x in self.proc.stdout.readline().strip().split()]

    def save_ron(self, out_path: Path, genome: list[int]) -> int:
        assert self.proc.stdin and self.proc.stdout
        flat = " ".join(str(v) for v in genome)
        with checkpoint_staging(out_path) as partial:
            self.proc.stdin.write(f"SAVE_RON {partial}\t{flat}\n")
            self.proc.stdin.flush()
            resp = self.proc.stdout.readline().split()
            if len(resp) != 2 or resp[0] != "OK":
                raise RuntimeError(f"SAVE_RON failed: {resp}")
            size = int(resp[1])
        return size

    def close(self) -> None:
        if self.proc.poll() is None and self.proc.stdin:
            try:
                self.proc.stdin.write("QUIT\n")
                self.proc.stdin.flush()
            except OSError:
                pass
            self.proc.wait(timeout=5)


def build_bounds_and_sigmas() -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    # 7 authority scalars + 2178 weights/biases = 2185 dims
    lo = [120.0, 40.0, 42.0, 52.0, 4.0, 104.0, 120.0]
    hi = [950.0, 250.0, 75.0, 96.0, 16.0, 150.0, 750.0]
    sig = [40.0, 20.0, 3.0, 3.0, 1.5, 4.0, 45.0]

    layer_shapes = [
        (LEG_HID * LEG_IN, LEG_HID),
        (LEG_EMB * LEG_HID, LEG_EMB),
        (MOTOR_HID * MOTOR_IN, MOTOR_HID),
        (MOTOR_OUT * MOTOR_HID, MOTOR_OUT),
        (FOOT_HID * FOOT_IN, FOOT_HID),
        (FOOT_OUT * FOOT_HID, FOOT_OUT),
        (LIMP_HULL_HID * LIMP_HULL_IN, LIMP_HULL_HID),
        (LIMP_HULL_OUT * LIMP_HULL_HID, LIMP_HULL_OUT),
        (LIMP_LEG_HID * LIMP_LEG_IN, LIMP_LEG_HID),
        (LIMP_LEG_OUT * LIMP_LEG_HID, LIMP_LEG_OUT),
    ]
    for w_len, b_len in layer_shapes:
        lo.extend([-127.0] * w_len)
        hi.extend([127.0] * w_len)
        sig.extend([6.5] * w_len)
        lo.extend([-2048.0] * b_len)
        hi.extend([2048.0] * b_len)
        sig.extend([12.0] * b_len)

    return np.array(lo), np.array(hi), np.array(sig)


def quantize_vec(x: np.ndarray, lo: np.ndarray, hi: np.ndarray) -> list[int]:
    return np.clip(np.rint(x), lo, hi).astype(np.int32).tolist()


def publish_course_checks(report, source, destination, selection_start):
    with report.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream))
    tapes = set(source.glob("*.rtsr"))
    if not tapes:
        return  # Pre-existing workers still provide the CSV without tapes.
    checks = []
    for index, row in enumerate(rows):
        roles = [("rules", "base", "Обычные правила"), ("candidate", "ml", "Обученная модель")]
        if "start_score" in row and (index in selection_start or row["start_score"]):
            if selection_start.get(index) != float(row["start_score"]):
                raise ValueError(f"Walking start replay score does not match the recorded course: {index}")
            roles.append(("start", "start", "Модель в начале отбора"))
        for role, column, label in roles:
            tape = source / f"{index}-{role}.rtsr"
            with tape.open("rb") as stream:
                magic, version, start, end = struct.unpack("<8sIII", stream.read(20))
            arrived = row[f"{column}_arrived"]
            if (magic, version) != (b"RTSLAB01", 1) or end - start != int(row[f"{column}_ticks"]) \
                    or arrived not in ("true", "false"):
                raise ValueError(f"Walking replay does not match the benchmark: {tape.name}")
            checks.append((tape, label, role, index, row, column, arrived))
    if {tape for tape, *_ in checks} != tapes:
        raise ValueError("Walking benchmark produced unexpected course recordings")
    destination.mkdir(parents=True, exist_ok=True)
    for tape, *_ in checks:
        tape.replace(destination / tape.name)
    for tape, label, role, index, row, column, arrived in checks:
        lab.attempt(destination / tape.name, f"{label} · {row['scenario']}", "verify", 0,
                    "walking-check", candidate=role, course=index, split=row["split"],
                    score=float(row[f"{column}_score"]), outcome=int(arrived == "true"))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rust-bin", type=Path, required=True)
    ap.add_argument("--out-ron", type=Path, default=Path("data/walking-ml.ron"))
    ap.add_argument("--init-ron", type=Path, default=None)
    ap.add_argument("--report-dir", type=Path, default=Path("out/walking-ml-v4-20261121"))
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--engine-courses", action="store_true", help="Score and replay the same game courses")
    ap.add_argument("--watch-every", type=watch_interval, default=os.environ.get("RTS_ML_ATTEMPT_EVERY", "10"),
                    help="Record the first candidate and every Nth candidate after that (0 disables)")
    ap.add_argument("--qat-epochs", type=int, default=650)
    ap.add_argument("--cma-gens-intact", type=int, default=10)
    ap.add_argument("--cma-gens-damaged", type=int, default=10)
    ap.add_argument("--cma-gens-joint", type=int, default=6)
    ap.add_argument("--popsize", type=int, default=16)
    ap.add_argument("--seed", type=int, default=20261121)
    ap.add_argument("--learning-rate", type=float)
    ap.add_argument("--weight-decay", type=float, default=1e-4)
    ap.add_argument("--gradient-clip", type=float, default=25.0)
    ap.add_argument("--anchor-l2", type=float)
    ap.add_argument("--sigma-intact", type=float, default=0.35)
    ap.add_argument("--sigma-damaged", type=float, default=0.25)
    ap.add_argument("--sigma-joint", type=float, default=0.20)
    ap.add_argument("--reuse-oracle", action="store_true")
    args = ap.parse_args()

    if args.engine_courses:
        capability = subprocess.run(
            [str(args.rust_bin), "--engine-courses-version"], capture_output=True,
            encoding="utf-8", timeout=10,
        )
        if capability.returncode != 0 or capability.stdout.strip() != "1":
            raise RuntimeError("Воркер ходьбы не поддерживает зачётные трассы. Соберите train_walking_ml заново.")

    torch.manual_seed(args.seed)
    np.random.seed(args.seed)
    torch.set_num_threads(min(64, args.threads))

    args.report_dir.mkdir(parents=True, exist_ok=True)
    oracle_tsv = args.report_dir / "oracle-dataset.tsv"

    t_total = time.perf_counter()
    lab.stage("oracle", "Rust собирает примеры шагов, опор и восстановления")
    if args.reuse_oracle and oracle_tsv.exists():
        print(f"=== Step 1/4: Reusing Counterfactual Oracle ({oracle_tsv}) ===", flush=True)
    else:
        print("=== Step 1/4: Generating Counterfactual Multi-Tick Rollout Oracle (Rust) ===", flush=True)
        subprocess.run(
            [str(args.rust_bin), "--dump-oracle", str(oracle_tsv), "--threads", str(args.threads)],
            check=True,
        )
    data = load_oracle_dataset(oracle_tsv)
    lab.metrics("oracle", 1, motor_samples=len(data['m_tgt']), limp_samples=len(data['l_htgt']), foot_samples=len(data['f_tgt']))
    print(
        f"Loaded counterfactual oracle tensors: motor={len(data['m_tgt'])} limp={len(data['l_htgt'])} foot={len(data['f_tgt'])}",
        flush=True,
    )

    print("\n=== Step 2/4: PyTorch Advantage-Weighted QAT (STE + AdamW + CosineAnnealingLR) ===", flush=True)
    env, _ = watch_environment(args.report_dir / "attempts", args.watch_every, Path.cwd())
    env["RTS_ML_WALK_LIVE"] = "1" if lab.run_directory() is not None and args.watch_every else "0"
    preview = "live" if env["RTS_ML_WALK_LIVE"] == "1" else (
        "leaders" if env.get("RTS_ML_RECORD_LEADERS") == "1" else "disabled"
    )
    server = RustSimServer(args.rust_bin, args.threads, env=env, engine_courses=args.engine_courses)
    init_genome: list[int] | None = None
    init_scalars = [580, 140, 58, 64, 13, 126, 674]
    net = WalkingMlQatNet()
    if args.init_ron is not None and args.init_ron.exists():
        init_genome = server.load_ron(args.init_ron)
        init_scalars = net.load_quantized_genome(init_genome)
        print(f"  Warm-started QAT network from {args.init_ron} (scalars={init_scalars})", flush=True)
        # Freeze universal LegEncoder & already closed-loop-optimized Limp heads during warm-start QAT
        # so open-loop probe MSE does not shrink closed-loop counterbalance gains on unseen Hexapod!
        for frozen_mod in (
            net.leg_l1,
            net.leg_l2,
            net.limp_hull_l1,
            net.limp_hull_l2,
            net.limp_leg_l1,
            net.limp_leg_l2,
        ):
            for p in frozen_mod.parameters():
                p.requires_grad_(False)
        trainable_params = [p for p in net.parameters() if p.requires_grad]
        opt = torch.optim.AdamW(
            trainable_params,
            lr=0.12 if args.learning_rate is None else args.learning_rate,
            weight_decay=args.weight_decay,
        )
    else:
        opt = torch.optim.AdamW(
            net.parameters(),
            lr=0.45 if args.learning_rate is None else args.learning_rate,
            weight_decay=args.weight_decay,
        )
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(1, args.qat_epochs), eta_min=0.01)

    t_qat = time.perf_counter()
    lab.stage("qat", "MotorHead, LimpHead и FootholdHead учатся на примерах", args.qat_epochs)
    if lab.run_directory() is not None:
        starting = args.report_dir / "checkpoint-start.ron"
        server.save_ron(starting, init_genome if init_genome is not None else net.export_quantized_genome(init_scalars))
        lab.artifact(starting, "Стартовый пакет" if init_genome is not None else "До обучения", "qat", 0, "checkpoint")
    for ep in range(1, args.qat_epochs + 1):
        opt.zero_grad()

        pred_motor = net.forward_motor(
            data["m_lf"], data["m_lp"], data["m_lr"], data["m_bal"], data["m_tail"]
        )
        motor_elem = F.smooth_l1_loss(pred_motor, data["m_tgt"], reduction="none", beta=8.0).mean(dim=-1)
        loss_motor = (motor_elem * data["m_w"]).sum() / data["m_w"].sum().clamp(min=1.0)

        pred_hull, pred_leg = net.forward_limp(
            data["l_lf"], data["l_lp"], data["l_lr"], data["l_side"], data["l_qud"], data["l_bal"]
        )
        hull_elem = F.smooth_l1_loss(pred_hull, data["l_htgt"], reduction="none", beta=8.0).mean(dim=-1)
        loss_hull = (hull_elem * data["l_w"]).sum() / data["l_w"].sum().clamp(min=1.0)

        leg_mask = data["l_lh"].unsqueeze(-1) * data["l_w"].unsqueeze(-1).unsqueeze(-1)
        loss_leg = (
            F.smooth_l1_loss(pred_leg, data["l_ltgt"], reduction="none", beta=8.0) * leg_mask
        ).sum() / leg_mask.sum().clamp(min=1.0)

        pred_foot = net.forward_foot(data["f_x"])
        loss_foot = F.smooth_l1_loss(pred_foot, data["f_tgt"], beta=8.0)

        loss = loss_motor + 1.35 * loss_hull + 0.75 * loss_leg + 0.45 * loss_foot
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), args.gradient_clip)
        opt.step()
        sched.step()

        if lab.run_directory() is not None:
            lab.metrics("qat", ep, loss=loss.item(), motor_loss=loss_motor.item(),
                        limp_hull_loss=loss_hull.item(), limp_leg_loss=loss_leg.item(), foot_loss=loss_foot.item())
        if ep == 1 or ep % 100 == 0 or ep == args.qat_epochs:
            print(
                f"  [PyTorch QAT epoch {ep:03d}/{args.qat_epochs}] total={loss.item():.3f} "
                f"(motor={loss_motor.item():.2f}, limp_hull={loss_hull.item():.2f}, "
                f"limp_leg={loss_leg.item():.2f}, foot={loss_foot.item():.2f})",
                flush=True,
            )
    print(f"PyTorch QAT finished in {time.perf_counter() - t_qat:.2f}s", flush=True)

    qat_genome = net.export_quantized_genome(init_scalars)

    print("\n=== Step 3/4: Closed-Loop Fine-Tuning via Nikolaus Hansen's `pycma` (sep-CMA-ES) ===", flush=True)
    history_path = args.report_dir / "training-history.csv"
    lab.stage("arena", "Оценка контроллера до обучения, после QAT и после отбора", 3, preview=preview)
    try:
        base_all, base_intact, base_damaged, base_holdout = server.baseline()
        qat_intact = server.eval_batch("INTACT", [qat_genome])[0]
        qat_damaged = server.eval_batch("DAMAGED", [qat_genome])[0]
        qat_all = server.eval_batch("ALL", [qat_genome])[0]
        qat_holdout = server.eval_batch("HOLDOUT", [qat_genome])[0]

        print(
            f"  Baseline (disabled_zero): all={base_all:.2f} intact={base_intact:.2f} "
            f"damaged={base_damaged:.2f} unseen_holdout={base_holdout:.2f}",
            flush=True,
        )
        print(
            f"  Post-PyTorch QAT Raw    : all={qat_all:.2f} intact={qat_intact:.2f} "
            f"damaged={qat_damaged:.2f} unseen_holdout={qat_holdout:.2f}",
            flush=True,
        )

        lo, hi, sig = build_bounds_and_sigmas()

        zero_net = WalkingMlQatNet()
        with torch.no_grad():
            zero_net.leg_l1.weight.copy_(net.leg_l1.weight)
            zero_net.leg_l1.bias.copy_(net.leg_l1.bias)
            zero_net.leg_l2.weight.copy_(net.leg_l2.weight)
            zero_net.leg_l2.bias.copy_(net.leg_l2.bias)
            zero_net.motor_l1.weight.copy_(net.motor_l1.weight)
            zero_net.motor_l1.bias.copy_(net.motor_l1.bias)
            zero_net.motor_l2.weight.zero_()
            zero_net.motor_l2.bias.copy_(torch.tensor([127.0, 127.0, 0.0, -127.0, 0.0, 16.0]))
            zero_net.foot_l1.weight.copy_(net.foot_l1.weight)
            zero_net.foot_l1.bias.copy_(net.foot_l1.bias)
            zero_net.foot_l2.weight.copy_(net.foot_l2.weight * 0.5)
            zero_net.foot_l2.bias.copy_(net.foot_l2.bias * 0.5)
            zero_net.limp_hull_l1.weight.copy_(net.limp_hull_l1.weight)
            zero_net.limp_hull_l1.bias.copy_(net.limp_hull_l1.bias)
            zero_net.limp_hull_l2.weight.zero_()
            zero_net.limp_hull_l2.bias.copy_(torch.tensor([32.0, 0.0, 0.0, 0.0]))
            zero_net.limp_leg_l1.weight.copy_(net.limp_leg_l1.weight)
            zero_net.limp_leg_l1.bias.copy_(net.limp_leg_l1.bias)
            zero_net.limp_leg_l2.weight.zero_()
            zero_net.limp_leg_l2.bias.zero_()
        identity_genome = zero_net.export_quantized_genome(init_scalars)

        x_qat = np.array(qat_genome, dtype=np.float64)
        x_id = np.array(identity_genome, dtype=np.float64)
        x_cur = x_qat.copy()

        # Exact readout-head & scalar index blocks in 2185-vector (preserving QAT hidden L1 & LegEncoder
        # representations against finite-sample CMA drift on unseen 6-leg morphologies!):
        # [0..7]: scalars (0,1 motor/foot; 2..7 limp)
        # [7..351]: leg_enc (192+16 + 128+8 = 344)
        # [351..851]: motor_l1 (500), [851..977]: motor_l2 (126)
        # [977..1249]: foot_l1 (272), [1249..1266]: foot_l2 (17)
        # [1266..1666]: limp_hull_l1 (400), [1666..1734]: limp_hull_l2 (68)
        # [1734..2134]: limp_leg_l1 (400), [2134..2185]: limp_leg_l2 (51)
        intact_idx = np.array([0, 1] + list(range(851, 977)) + list(range(1249, 1266)), dtype=np.int32)
        damaged_idx = np.array(
            [2, 3, 4, 5, 6] + list(range(1666, 1734)) + list(range(2134, 2185)), dtype=np.int32
        )
        joint_readout_idx = np.concatenate([intact_idx, damaged_idx])

        # Calibrate readout temperature `alpha` in [0..1] (no >1.0 open-loop extrapolation!)
        alphas = [1.0] if init_genome is not None else [0.0, 0.25, 0.50, 0.75, 0.90, 1.0]
        int_cands = []
        for a in alphas:
            v = x_cur.copy()
            v[intact_idx] = np.clip(x_id[intact_idx] + a * (x_qat[intact_idx] - x_id[intact_idx]), lo[intact_idx], hi[intact_idx])
            int_cands.append(quantize_vec(v, lo, hi))
        int_scores = server.eval_batch("ALL", int_cands)
        best_ai = alphas[int(np.argmax(int_scores))]
        x_cur[intact_idx] = np.clip(x_id[intact_idx] + best_ai * (x_qat[intact_idx] - x_id[intact_idx]), lo[intact_idx], hi[intact_idx])

        dmg_cands = []
        for a in alphas:
            v = x_cur.copy()
            v[damaged_idx] = np.clip(x_id[damaged_idx] + a * (x_qat[damaged_idx] - x_id[damaged_idx]), lo[damaged_idx], hi[damaged_idx])
            dmg_cands.append(quantize_vec(v, lo, hi))
        dmg_scores = server.eval_batch("DAMAGED", dmg_cands)
        best_ad = alphas[int(np.argmax(dmg_scores))]
        x_cur[damaged_idx] = np.clip(x_id[damaged_idx] + best_ad * (x_qat[damaged_idx] - x_id[damaged_idx]), lo[damaged_idx], hi[damaged_idx])

        cal_g = quantize_vec(x_cur, lo, hi)
        if lab.run_directory() is not None:
            warmstart = args.report_dir / "checkpoint-warmstart.ron"
            server.save_ron(warmstart, cal_g)
            lab.artifact(warmstart, "Модель после QAT и калибровки", "arena", 2, "checkpoint")
        qat_intact = server.eval_batch("INTACT", [cal_g])[0]
        qat_damaged = server.eval_batch("DAMAGED", [cal_g])[0]
        qat_all = server.eval_batch("ALL", [cal_g])[0]
        calibrated_courses = server.last_courses[0]
        qat_holdout = server.eval_batch("HOLDOUT", [cal_g])[0]
        lab.metrics("arena", 1, baseline=base_all, baseline_holdout=base_holdout)
        lab.metrics("arena", 2, warmstart=qat_all, holdout=qat_holdout)
        start_courses = calibrated_courses + server.last_courses[0]
        lab.course_progress(0, cal_g, start_courses)
        print(
            f"  Post-QAT Calibrated (a_int={best_ai:.2f}, a_dmg={best_ad:.2f}): "
            f"all={qat_all:.2f} intact={qat_intact:.2f} damaged={qat_damaged:.2f} unseen_holdout={qat_holdout:.2f}",
            flush=True,
        )

        with history_path.open("w", newline="", encoding="utf-8") as hfile:
            writer = csv.writer(hfile)
            writer.writerow(
                ["global_gen", "stage", "stage_gen", "pop_mean", "pop_best", "incumbent_best", "holdout", "wall_ms"]
            )
            global_gen = 0

            def run_pycma_subspace(
                stage_name: str,
                eval_mode: str,
                active_indices: np.ndarray,
                n_gens: int,
                sigma0: float,
            ) -> None:
                nonlocal x_cur, global_gen
                if n_gens <= 0:
                    return
                stage_title = {
                    "pycma_intact": "CMA-ES: ходьба, повороты и постановка ноги",
                    "pycma_damaged": "CMA-ES: восстановление после потери опоры",
                    "pycma_joint": "CMA-ES: совместная настройка четырёх выходных голов",
                }
                lab.stage(stage_name, stage_title[stage_name], n_gens, preview=preview)
                sub_x0 = x_cur[active_indices].copy()
                sub_lo = lo[active_indices]
                sub_hi = hi[active_indices]
                sub_stds = sig[active_indices]

                incumbent_x = x_cur.copy()
                incumbent_score = server.eval_batch(
                    eval_mode, [quantize_vec(incumbent_x, lo, hi)], stage_name, 0,
                )[0]
                incumbent_courses = server.last_courses[0]
                # Also test pure identity fallback on this subspace so incumbent >= baseline!
                id_try = x_cur.copy()
                id_try[active_indices] = x_id[active_indices]
                id_score = server.eval_batch(eval_mode, [quantize_vec(id_try, lo, hi)], stage_name, 0)[0]
                if id_score > incumbent_score:
                    incumbent_score = id_score
                    incumbent_x = id_try.copy()
                    incumbent_courses = server.last_courses[0]
                    sub_x0 = incumbent_x[active_indices].copy()

                es = cma.CMAEvolutionStrategy(
                    sub_x0.tolist(),
                    sigma0,
                    {
                        "CMA_diagonal": True,
                        "popsize": args.popsize,
                        "CMA_stds": sub_stds.tolist(),
                        "bounds": [sub_lo.tolist(), sub_hi.tolist()],
                        "seed": args.seed + global_gen * 101,
                        "verbose": -9,
                    },
                )

                for g in range(1, n_gens + 1):
                    t0 = time.perf_counter()
                    ask_list = es.ask()
                    batch_genomes: list[list[int]] = []
                    full_vecs: list[np.ndarray] = []
                    regs: list[float] = []
                    denom = np.maximum(sub_stds, 1.0)
                    for cand in ask_list:
                        cand_arr = np.clip(np.asarray(cand, dtype=np.float64), sub_lo, sub_hi)
                        v = incumbent_x.copy()
                        v[active_indices] = cand_arr
                        full_vecs.append(v)
                        batch_genomes.append(quantize_vec(v, lo, hi))
                        l2_w = args.anchor_l2 if args.anchor_l2 is not None else (0.12 if init_genome is not None else 0.045)
                        regs.append(l2_w * float(np.mean(((cand_arr - sub_x0) / denom) ** 2)))

                    lab.begin_generation(stage_name, g, len(batch_genomes))
                    scores = server.eval_batch(eval_mode, batch_genomes, stage_name, g)
                    # `pycma` minimizes -> pass `-(score - proximal_l2_anchor)`!
                    es.tell(ask_list, [-(s - r) for s, r in zip(scores, regs)])

                    gen_best_idx = int(np.argmax(scores))
                    improved = False
                    if scores[gen_best_idx] > incumbent_score + 0.01:
                        incumbent_score = scores[gen_best_idx]
                        incumbent_x = full_vecs[gen_best_idx].copy()
                        incumbent_courses = server.last_courses[gen_best_idx]
                        improved = True

                    # Also check `es.result.xfavorite` (mean of CMA distribution)!
                    fav_v = incumbent_x.copy()
                    fav_v[active_indices] = np.clip(
                        np.asarray(es.result.xfavorite, dtype=np.float64), sub_lo, sub_hi
                    )
                    fav_score = server.eval_batch(eval_mode, [quantize_vec(fav_v, lo, hi)], stage_name, g)[0]
                    if fav_score > incumbent_score + 0.01:
                        incumbent_score = fav_score
                        incumbent_x = fav_v.copy()
                        incumbent_courses = server.last_courses[0]
                        improved = True

                    if (improved or g in (1, n_gens) or g % 5 == 0) and lab.run_directory() is not None:
                        preview = args.report_dir / f"preview-{stage_name}-{g:04d}.ron"
                        server.save_ron(preview, quantize_vec(incumbent_x, lo, hi))
                        label = "Новый лидер" if improved else "Лидер без улучшения"
                        lab.artifact(preview, label, stage_name, g, "checkpoint")

                    incumbent_genome = quantize_vec(incumbent_x, lo, hi)
                    hold = float("nan")
                    holdout_courses = []
                    if g % 5 == 0 or g == n_gens:
                        hold = server.eval_batch("HOLDOUT", [incumbent_genome], stage_name, g)[0]
                        holdout_courses = server.last_courses[0]
                    ms = int((time.perf_counter() - t0) * 1000.0)
                    global_gen += 1
                    pop_mean = float(np.mean(scores))
                    pop_best = float(np.max(scores))
                    lab.population(stage_name, g, scores, anchor_penalty=regs)
                    lab.metrics(stage_name, g, champion=incumbent_score, holdout=hold)
                    lab.course_progress(global_gen, incumbent_genome, incumbent_courses + holdout_courses)
                    writer.writerow(
                        [global_gen, stage_name, g, f"{pop_mean:.4f}", f"{pop_best:.4f}", f"{incumbent_score:.4f}", f"{hold:.4f}", ms]
                    )
                    hfile.flush()
                    if g == 1 or g % 5 == 0 or g == n_gens:
                        print(
                            f"  [{stage_name} gen {g:02d}/{n_gens:02d}] pop_mean={pop_mean:7.2f} "
                            f"pop_best={pop_best:7.2f} incumbent={incumbent_score:7.2f} holdout={hold:7.2f} ({ms} ms)",
                            flush=True,
                        )

                x_cur = incumbent_x
                if lab.run_directory() is not None:
                    checkpoint = args.report_dir / f"checkpoint-{stage_name}.ron"
                    server.save_ron(checkpoint, quantize_vec(x_cur, lo, hi))
                    lab.artifact(checkpoint, "Веса после этапа", stage_name, n_gens, "checkpoint")

            # Subspace 1: Intact rough terrain, turns & blast shoves (`MotorHead` + `FootholdHead` readouts)
            run_pycma_subspace("pycma_intact", "ALL", intact_idx, args.cma_gens_intact, args.sigma_intact)
            # Subspace 2: Damaged limb-loss & blast shoves (`LimpHullHead` + `LimpLegHead` readouts)
            run_pycma_subspace("pycma_damaged", "DAMAGED", damaged_idx, args.cma_gens_damaged, args.sigma_damaged)
            # Subspace 3: Joint 269-dim readout polish across all 4 heads + 7 scalars (Pareto-guarded)
            pre_joint_x = x_cur.copy()
            pre_joint_g = quantize_vec(pre_joint_x, lo, hi)
            pre_all = server.eval_batch("ALL", [pre_joint_g])[0]
            pre_intact = server.eval_batch("INTACT", [pre_joint_g])[0]
            pre_damaged = server.eval_batch("DAMAGED", [pre_joint_g])[0]
            run_pycma_subspace("pycma_joint", "ALL", joint_readout_idx, args.cma_gens_joint, args.sigma_joint)
            post_joint_g = quantize_vec(x_cur, lo, hi)
            post_all = server.eval_batch("ALL", [post_joint_g])[0]
            post_intact = server.eval_batch("INTACT", [post_joint_g])[0]
            post_damaged = server.eval_batch("DAMAGED", [post_joint_g])[0]
            if post_all < pre_all or post_intact < pre_intact - 0.15 or post_damaged < pre_damaged - 0.15:
                print(
                    f"  [pycma_joint Pareto guard] keeping pre-joint split-optimal vector "
                    f"(all {pre_all:.2f}->{post_all:.2f}, intact {pre_intact:.2f}->{post_intact:.2f}, damaged {pre_damaged:.2f}->{post_damaged:.2f})",
                    flush=True,
                )
                x_cur = pre_joint_x
                lab.emit("gate", stage="pycma_joint", passed=False,
                         message="Совместная настройка ухудшила один из режимов. Выбраны веса до этого этапа.")

            final_genome = quantize_vec(x_cur, lo, hi)
            final_all = server.eval_batch("ALL", [final_genome])[0]
            final_courses = server.last_courses[0]
            final_intact = server.eval_batch("INTACT", [final_genome])[0]
            final_damaged = server.eval_batch("DAMAGED", [final_genome])[0]
            final_holdout = server.eval_batch("HOLDOUT", [final_genome])[0]

            ron_bytes = server.save_ron(args.out_ron, final_genome)
            lab.artifact(args.out_ron, "Итоговые веса", kind="checkpoint")
            lab.metrics("arena", 3, final_score=final_all, final_holdout=final_holdout)
            lab.course_progress(global_gen + 1, final_genome, final_courses + server.last_courses[0], is_final=True)
            print(f"\nSaved validated {ron_bytes}-byte RON weights to {args.out_ron}", flush=True)

            summary = {
                "optimizer_pipeline": "PyTorch 2.15 QAT (STE + AdamW + CosineAnnealingLR) -> pycma 4.6 sep-CMA-ES",
                "engine_courses": args.engine_courses,
                "parameters_total": len(final_genome),
                "baseline": {
                    "intact": base_intact,
                    "damaged": base_damaged,
                    "all_train": base_all,
                    "unseen_holdout": base_holdout,
                },
                "post_pytorch_qat": {
                    "intact": qat_intact,
                    "damaged": qat_damaged,
                    "all_train": qat_all,
                    "unseen_holdout": qat_holdout,
                },
                "final_trained": {
                    "intact": final_intact,
                    "damaged": final_damaged,
                    "all_train": final_all,
                    "unseen_holdout": final_holdout,
                },
                "wall_seconds": round(time.perf_counter() - t_total, 2),
            }
            (args.report_dir / "summary.json").write_text(
                json.dumps(summary, indent=2), encoding="utf-8"
            )
            lab.artifact(args.report_dir / "summary.json", "Сравнение базового, QAT и итогового контроллеров")
            lab.artifact(history_path, "История отбора по поколениям")
    finally:
        server.close()

    print("\n=== Step 4/4: Detailed Per-Scenario A/B Verification ===", flush=True)
    lab.stage("verify", "Сравнение на игровых трассах" if args.engine_courses
              else "Сравнение на отдельных сценариях, включая шестиногий ходок",
              preview="final_course_checks" if args.engine_courses else "reports")
    report = args.report_dir / "benchmark-comparison.csv"
    command = [str(args.rust_bin), "--benchmark", str(args.out_ron), "--csv", str(report),
               "--threads", str(args.threads), *(["--engine-courses"] if args.engine_courses else [])]
    if args.engine_courses and lab.run_directory() is not None:
        with tempfile.TemporaryDirectory(prefix=".walking-checks-", dir=args.report_dir) as temporary:
            command.extend(("--selection-start", str(warmstart)))
            subprocess.run(command, env={**os.environ, "RTS_ML_WALK_CHECK_REPLAYS": temporary}, check=True)
            publish_course_checks(report, Path(temporary), args.report_dir / "course-checks",
                                  {course["id"]: course["score"] for course in start_courses})
    else:
        subprocess.run(command, check=True)
    label = ("По трассам: балл, время, прогресс и застревания" if args.engine_courses
             else "По сценариям: балл, прогресс, застревания и скольжение")
    lab.artifact(report, label, "verify")
    if lab.run_directory() is not None:
        with report.open(encoding="utf-8", newline="") as stream:
            for step, row in enumerate(csv.DictReader(stream), 1):
                lab.emit("evaluation", stage="verify", step=step, id=row["scenario"], split=row["split"],
                         values={key: float(row[key]) for key in ("base_score", "ml_score", "delta_score")})


if __name__ == "__main__":
    main()
