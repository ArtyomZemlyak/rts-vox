import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import mycelium_contact as contact, mycelium_fan as fan
else:
    import mycelium_contact as contact, mycelium_fan as fan


class FanTest(unittest.TestCase):
    def test_crosslink_ends_run_and_lateral_span_excludes_main_axis(self):
        points = [(0,0,0),(1,0,0),(2,0,0),(3,1,0),(4,1,0),(1,0,1),(2,0,1)]
        g = fan.Graph()
        nodes = [(0,i,*points[i],1,1,j,1) for i,j in enumerate((-1,0,1,2,3,1,5))]
        roles = [(0,i,9 if i==6 else 8,0) for i in range(7)]
        g.update(0,nodes,roles,[(0,2,6,1)])
        hit = fan.arrival(g,4,points[4],4)
        self.assertEqual(hit["carrier_degree"],1)
        self.assertEqual(hit["run_dm"],round(1+math.sqrt(2),3))
        self.assertEqual(hit["straight"],round(math.sqrt(5)/(1+math.sqrt(2)),5))
        self.assertEqual(hit["side_width_dm"],1)
        self.assertEqual(hit["side_fronts"],1)
        g.update(1,[],[],[(1,2,6,0)])
        self.assertEqual(fan.arrival(g,4,points[4],4)["run_dm"],3.414)
        self.assertEqual(fan.arrival(g,4,points[4],1)["side_scouts"],0)
        self.assertEqual(fan.disk_area(0,0,1,6,6),3)

    def test_delivery_requires_flow_queue_and_first_arrival(self):
        def ready():
            g, ledger = fan.Graph(),fan.Trace()
            g.update(0,[(0,0,0,1,0,1,1,-1,1),(0,1,1,1,0,1,1,0,1)],
                     [(0,0,0,0),(0,1,8,0)],[])
            ledger.advance(0,g,1,0,0,[(0,1,1,0,3,6)],True,1)
            return g,ledger
        for reason,flow,loss,credit,post in [
                ("missing_flow",0,0,6,[]), ("loss",0,6,0,[]),
                ("queue",4,0,6,[(1,1,1,0,3,6)]), ("credit",4,0,7,[])]:
            g,trace = ready()
            g.update(1,[],[(1,1,flow,2)],[])
            trace.advance(1,g,1,credit,loss,post,False,None)
            self.assertFalse(trace.received)
            self.assertEqual(trace.gaps,{reason:1})
        g,trace = ready()
        g.update(1,[],[(1,1,4,1)],[])
        trace.advance(1,g,1,1,0,[(1,0,1,0,3,5),(1,1,1,0,3,6)],True,2)
        self.assertEqual(trace.received,{1:1})
        g.update(2,[],[(2,1,4,2)],[])
        trace.advance(2,g,1,5,0,[(2,0,1,0,3,6)],False,None)
        self.assertEqual(trace.received,{1:6})
        self.assertFalse(trace.strong[2])  # arrived but not yet accepted
        g.update(3,[],[(3,1,0,2)],[])
        trace.advance(3,g,1,6,0,[],False,None)
        self.assertEqual(trace.received,{1:6,2:6})
        self.assertEqual(len(trace.strong[2]),1)
        self.assertEqual(trace.promoted[2],trace.strong[2])
        self.assertFalse(trace.strong[1])
        g.update(4,[(4,1,1,1,0,0,0,-1,1)],[],[])
        g.update(5,[(5,1,1,1,0,1,1,0,1)],[],[])
        self.assertNotIn(g.edge(1,0),trace.strong[2])

    def test_credit_on_already_reinforced_channel_is_not_a_new_promotion(self):
        g,trace = fan.Graph(),fan.Trace()
        g.update(0,[(0,0,0,1,0,1,1,-1,1),(0,1,1,1,0,1,1,0,305),
                    (0,2,0,1,1,1,1,0,768)],
                 [(0,0,0,0),(0,1,0,2),(0,2,0,4)],[])
        trace.advance(0,g,1,0,0,[(0,1,1,0,3,6)],True,0)
        g.update(1,[],[(1,1,4,2)],[])
        trace.advance(1,g,1,6,0,[],False,None)
        self.assertEqual(trace.received,{0:6})
        self.assertEqual(trace.paid[0],{g.edge(1,0)})
        self.assertEqual(trace.strong[0],trace.paid[0])
        self.assertFalse(trace.promoted[0])
        self.assertNotIn(g.edge(2,0),trace.paid[0])

    def fixture(self,folder,receipts):
        tuning = folder/"growth.ron"
        tuning.write_text("(smell:12,range_limit:144)",encoding="utf8")
        (folder/"source.ron").write_text(
            "(colony:Some((root:(10,10,10),reach:80,hops_per_tick:1,"
            "growth:Some((smell:3,range_limit:7,)))))",encoding="utf8")
        (folder/"verified.txt").write_text("ticks=4"+(" receipts=v1" if receipts else ""),encoding="utf8")
        data = {
            "map":["32,32,10,20"],
            "columns":["0,12,10,1","1,27,10,1"],
            "basins":["0,12,9,10,13,10,11,17,1,2,1,420,0",
                      "1,27,9,10,28,10,11,17,1,-1,0,0,1"],
            "ticks":["0,1,1,1,0,0,0,0,0,0,0,0,0","1,2,2,2,1,0,0,0,0,0,0,0,0",
                     "2,2,2,2,0,420,420,0,0,0,0,0,0","3,2,2,2,0,420,250,170,0,0,0,0,0",
                     "4,2,2,2,0,420,0,420,0,0,0,0,0"],
            "branches":["0,0,0,0,0,0,0,0","1,1,1,0,0,0,0,0","2,1,1,0,0,0,1,0",
                        "3,0,1,0,0,0,1,0","4,0,1,0,0,0,1,0"],
            "nodes":["0,0,10,10,10,1,1,-1,1","1,1,11,10,10,1,1,0,1"],
            "strands":["0,0,0,0","1,1,9,0","3,1,4,1","4,1,0,1"],
            "sensed":["1,12,9,10,17,1","2,12,9,10,17,0"],
            "harvest":["2,0,12,9,10,17,420"],
            "cargo":["2,11,10,10,17,420","3,10,10,10,17,250"],
            "canopy":["0,0,0,0,0,0","1,1,0,0,0,1","2,1,0,0,0,1",
                      "3,0,0,1,0,0","4,0,0,0,0,0"],
            "crosslinks":[],
        }
        if receipts:
            data["receipts"]=["2,12,9,10,17,420,1,0"]
        headings = dict(contact.HEADINGS,ticks=contact.TICKS,columns="basin x z cells",
                        basins=contact.BASINS,map="width_dm depth_dm ground_dm ticks_per_second",
                        canopy="tick scouts bridges flow reinforced fronts",crosslinks="tick a b present")
        for name,rows in data.items():
            (folder/(name+".csv")).write_text(headings[name].replace(" ",",")+"\n"+
                "".join(row+"\n" for row in rows),encoding="utf8")
        return tuning

    def test_receipt_legacy_partial_delivery_and_unseen_basin(self):
        for receipts in (True,False):
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                tuning = self.fixture(folder,receipts)
                series,rows = fan.measure(folder,tuning,None,4,contact)
                self.assertEqual(series["evidence"],"receipt_v1_replay" if receipts else "legacy_inference")
                self.assertEqual(series["limit"],7)
                self.assertEqual(series["gaps"],0)
                self.assertEqual(series["traced_mass"],420)
                self.assertEqual(rows[0]["first_credit"],3)
                self.assertEqual(rows[0]["delivered_edges"],1)
                self.assertEqual(rows[0]["first_reinforced"],0)
                self.assertEqual(rows[0]["end_visited"],1)
                self.assertEqual(rows[0]["pre_visited"],0)
                self.assertEqual(rows[1]["status"],"unseen")
                self.assertNotIn("run_dm",rows[1])
                prefix,partial = fan.measure(folder,tuning,1,4,contact)
                self.assertEqual(partial[0]["status"],"seen_only")
                self.assertIsNone(prefix["run_dm"])
                if receipts:
                    (folder/"receipts.csv").write_text("tick,x,y,z,material,mass,carrier,packet\n",
                                                      encoding="utf8")
                    with self.assertRaises(ValueError):
                        fan.measure(folder,tuning,None,4,contact)


if __name__ == "__main__":
    unittest.main()
