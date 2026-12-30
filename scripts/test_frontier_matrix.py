"""Tiny synthetic receipts, no game or saved worlds."""
import unittest

if __package__:
    from .frontier_matrix import audit, matrix, PAIRS, ROLES
else:
    from frontier_matrix import audit, matrix, PAIRS, ROLES


def match(pair=("Aliens", "Cybers"), tick=300, ore=(0, 0), reason="Headquarters", phase="Victory"):
    colony = "Mycelium" in pair
    field = "living-veins" if colony else "proving-ground-v2"
    goals = [960000 if s == "Mycelium" else 410000000 for s in pair]
    yield (f"FRONTIER_BEGIN player={pair[0]} rival={pair[1]} mode=Auto hz=20 stop=12400 "
           f"checkpoint=180 player_goal_iu={goals[0]} rival_goal_iu={goals[1]} field={field}")
    for t in sorted(set(range(0, tick, 120)) | {min(tick, 180), tick}):
        totals = ore if t == tick else (0, 0)
        delivered = totals[pair.index("Mycelium")] if colony else 0
        line = (f"FRONTIER_PROGRESS tick={t} phase={phase if t == tick else 'Fighting'} "
                f"colony={str(colony).lower()} colony_mined_iu={delivered} colony_delivered_iu={delivered} "
                "connected=0 held_iu=100 sunk_iu=0 ledger_delta_iu=0 hubs=0")
        for side, faction, quota, amount in zip(ROLES, pair, goals, totals):
            pct = min(amount, quota) * 1000 // quota
            line += (f" {side}_ore_iu={amount} {side}_ore_pct={pct // 10}.{pct % 10} "
                     f"{side}_fabricated_iu={500000000 if faction == 'Aliens' and t == tick else 0} "
                     f"{side}_store_iu=0 live_{side}=1 {side}_hubs=0 {side}_fabricators=0 "
                     f"{side}_active_miners=0 {side}_active_fabricators=0 "
                     f"{side}_hub_sites=0 {side}_hub_build_iu=0/0")
        yield line
    restored = min(tick, 180)
    yield (f"FRONTIER_END fail=0 tick={tick} phase={phase} outcome=Some(({phase}, {reason})) "
           f"orders=0 restored={restored} replay_ticks={tick-restored} hash=abc1234567890def")


class Proof(unittest.TestCase):
    def test_pairs(self):
        rows = [audit(match(pair)) for pair in reversed(PAIRS)]
        report = matrix(rows)
        self.assertTrue(report["passed"], [r["errors"] for r in rows])
        self.assertEqual(report["matches"][0]["player"], "Terrans")
        self.assertFalse(matrix(rows[:-1] + rows[:1])["passed"])
        self.assertFalse(matrix(rows, strict=False)["passed"])

    def test_early_and_partial(self):
        for tick in (120, 180):
            self.assertEqual(audit(match(tick=tick))["status"], "terminal_restore_only")
        lines = list(match())
        self.assertEqual(audit(lines[:-1])["status"], "incomplete")
        self.assertEqual(audit(lines[:-1]+["FRONTIER_FAIL fail=1 tick=300 battle unfinished"])["status"],
                         "stopped_without_receipt")
        for src, dst in (("ledger_delta_iu=0", "ledger_delta_iu=-1"), ("replay_ticks=120", "replay_ticks=0"),
                         ("player_ore_pct=0.0", "player_ore_pct=100.0"), ("rival=Cybers", "rival=Aliens"),
                         ("rival_fabricated_iu=0", "rival_fabricated_iu=1"), ("hubs=0", "hubs=1"),
                         ("proving-ground-v2", "living-veins")):
            self.assertTrue(audit([s.replace(src, dst) for s in lines])["errors"], src)
        self.assertTrue(audit(lines + lines)["errors"])
        self.assertTrue(audit(lines[:1]+lines[2:])["errors"])

    def test_quota_time_and_priority(self):
        pair = ("Mycelium", "Aliens")
        extraction = list(match(pair, ore=(960000, 0), reason="Extraction"))
        self.assertEqual(audit(extraction)["winner"], "Mycelium")
        self.assertTrue(audit([s.replace("colony_delivered_iu=960000", "colony_delivered_iu=0")
                               for s in extraction])["errors"])
        self.assertTrue(audit(match(pair, ore=(0, 0), reason="Extraction"))["errors"])
        self.assertFalse(audit(match(pair, ore=(960000, 410000000), reason="Extraction", phase="Draw"))["errors"])
        # Same displayed percentages, but the second side leads by one IU.
        timed = audit(match(pair, 12000, (480000, 205000001), "Time", "Defeat"))
        self.assertEqual(timed["winner"], "Aliens")
        self.assertTrue(audit(match(pair, 12000, (480000, 205000001), "Time", "Draw"))["errors"])
        self.assertTrue(audit(match(pair, 300, (480000, 205000001), "Time", "Defeat"))["errors"])
        self.assertFalse(audit(match(pair, 300, (960000, 0), "Headquarters", "Defeat"))["errors"])

    def test_optional_crawler_observations(self):
        lines = list(match())
        lines[1:1] = ["FRONTIER_CRAWLER_QUEUE tick=120 producer=2 work=2/240 paid_iu=10/1200",
                      "FRONTIER_CRAWLER_SPAWN tick=121 actor=3",
                      "FRONTIER_CRAWLER tick=240 actor=3 order=Dig([12, 15, 16]) cutting=true hauling=false held_iu=212"]
        r = audit(lines)
        self.assertEqual(r["first_sample_player_crawler_cutting"], 240)
        self.assertEqual(r["player_active_miners"], 0)
        self.assertEqual(r["player_ore_iu"], 0)


if __name__ == "__main__":
    unittest.main()
