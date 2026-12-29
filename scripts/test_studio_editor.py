"""Offline authoring checks. No renderer, browser, image codec or network needed."""

from functools import lru_cache
from html.parser import HTMLParser
import json
from pathlib import Path
import tempfile
import unittest

if __package__:
    from . import studio_editor as editor, studio_library as lib
else:
    import studio_editor as editor
    import studio_library as lib


@lru_cache
def catalog():
    return editor.catalogue()


class Page(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.scripts, self.ids, self.remotes = [], [], []
        self.in_script = False
        self.feed(html)

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            self.ids.append(attrs["id"])
        if "src" in attrs:
            self.remotes.append(attrs["src"])
        if tag == "script":
            self.scripts.append("")
            self.in_script = True

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_script = False

    def handle_data(self, data):
        if self.in_script:
            self.scripts[-1] += data


class StudioEditor(unittest.TestCase):
    def test_catalog_uses_the_actual_model_for_every_size(self):
        seen = set()
        for item in catalog()["items"]:
            self.assertEqual(len(item["models"]), len(item["variants"]) * len(item["scales"]))
            for shape in item["models"]:
                triple = item["id"], shape["variant"], shape["scale"]
                self.assertNotIn(triple, seen)
                seen.add(triple)
                source = lib.model(*triple)
                self.assertEqual(source["size"], shape["size"])
                self.assertEqual(source["step"], shape["step"])
                self.assertEqual(shape["boxes"], [
                    [*p["min"], *p["max"], p["material"], p.get("owner")]
                    for p in source["parts"]])
        self.assertGreaterEqual(len(seen), 100)

    def test_examples_build_and_saving_the_scatter_keeps_the_scene(self):
        for key, plan in catalog()["scenes"].items():
            original = lib.example_plan(key)
            self.assertNotIn("scatter", plan)
            self.assertEqual(original.get("reserved"), plan.get("reserved"))
            self.assertTrue(all("repeat" not in p for p in plan["placements"]))
            fixed = json.loads(json.dumps(plan))
            self.assertEqual(lib.compile_plan(fixed)[1], lib.compile_plan(original)[1])

    def test_graphics_are_optional_and_paths_are_relative(self):
        items = catalog()["resources"]
        self.assertEqual({r["family"] for r in items}, {"world", "foundry", "rail"})
        for item in items:
            self.assertNotIn("preview", item)
            self.assertTrue(item["files"])
            for file in item["files"]:
                self.assertFalse(Path(file).is_absolute())
                self.assertNotIn("..", Path(file).parts)

    def test_visual_meshes_are_whole_and_fit_the_physical_box(self):
        geometry = catalog()["geometry"]
        for key, rows in geometry.items():
            self.assertTrue(rows)
            self.assertEqual(len(rows) % 3, 0)
            for p in rows:
                self.assertEqual(len(p), 9)
                if key.startswith(("crag_", "shore_", "arc_", "fab_")):
                    self.assertTrue(all(0 <= v <= 1 for v in p[:3]))
        self.assertEqual(len([k for k in geometry if k.startswith("arc_")]), 43)
        self.assertEqual(len([k for k in geometry if k.startswith("fab_")]), 53)
        self.assertIn("pine", geometry)
        self.assertIn("pine_trunk", geometry)
        for entry in catalog()["items"]:
            for item in entry["models"]:
                for *_, owner in item["boxes"]:
                    if owner and owner.startswith(("crag_", "shore_", "arc_", "fab_")):
                        self.assertIn(owner[:-1]+"0", geometry)

    def test_self_contained_page_cannot_break_out_of_json(self):
        data = {**catalog(), "test": 'A </script><script src="network.js"> & Ё'}
        html = editor.document(data)
        for key, title in lib.LAYOUT_EXAMPLES.items():
            self.assertEqual(html.count(f'<option value="{key}">{title}</option>'), 1)
        page = Page(html)
        self.assertFalse(page.remotes)
        self.assertEqual(len(page.scripts), 2)
        self.assertEqual(len(page.ids), len(set(page.ids)))
        self.assertEqual(json.loads(page.scripts[0])["test"], data["test"])
        self.assertIn("function studioLayout", page.scripts[1])
        self.assertIn("function studioViewport", page.scripts[1])
        self.assertIn("transferHint", page.ids)
        self.assertIn("Перенести из мастерской", page.scripts[1])
        self.assertIn("studio-plan.json", page.scripts[1])

    def test_bundle_written_by_the_public_entry_point(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "preview" / "editor.html"
            result = lib.main(["editor", "--out", str(path)])
            self.assertEqual(result, 0)
            page = Page(path.read_text(encoding="utf-8"))
            self.assertEqual(json.loads(page.scripts[0])["scenes"], catalog()["scenes"])


if __name__ == "__main__":
    unittest.main()
