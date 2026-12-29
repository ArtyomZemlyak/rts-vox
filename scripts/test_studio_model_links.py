"""Offline links for paired world and model editors. No asset baking."""
import contextlib
from html.parser import HTMLParser
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from urllib.parse import unquote

if __package__:
    from . import studio_editor as editor
else:
    import studio_editor as editor


class Links(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.anchors = []
        self.current = []
        self.feed(html)

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "a":
            self.anchors.append(attrs)
        if attrs.get("aria-current") == "page":
            self.current.append(tag)


class Companion(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "Voxel-Studio.html"
        self.world = self.root / "World-Studio.html"
        # Use the actual map header, with only a tiny project. Same script
        # marker as studio_world_cli.document. No terrain or images required.
        shell = (editor.UI.parent / "studio_world/index.html").read_text(encoding="utf8")
        data = json.dumps({"href": self.out.name})
        self.map_html = shell.replace("<!--SCRIPTS-->", '<script id="project" type="application/json">'
                                      + data + "</script>")
        self.world.write_text(self.map_html, encoding="utf8")

    def test_ordinary_editor_stays_standalone_even_with_map_next_to_it(self):
        with patch.object(editor, "catalogue", return_value={"items": [], "scenes": {}}):
            editor.main(["--out", str(self.out)])
        page = self.out.read_text(encoding="utf8")
        self.assertNotIn("WORLD_HREF", page)
        self.assertNotIn(self.world.name, page)
        self.assertFalse(Links(page).anchors)

    def test_cli_exports_one_relative_map_link_and_keeps_embedded_data(self):
        sample = {"items": [], "scenes": {}, "label": "A </script> & Ё"}
        with patch.object(editor, "catalogue", return_value=sample):
            editor.main(["--out", str(self.out), "--world-page", str(self.world)])
        page = self.out.read_text(encoding="utf8")
        view = Links(page)
        self.assertEqual(view.current, ["span"])
        link, = view.anchors
        self.assertEqual(link["href"], "./World-Studio.html")
        self.assertEqual((link["target"], link["rel"]), ("_blank", "noopener"))
        self.assertNotIn(str(self.root), page)
        self.assertNotIn("WORLD_LINK", page)
        self.assertEqual(page.split('<script type="application/json" id="bundle">', 1)[1],
                         editor.document(sample).split('<script type="application/json" id="bundle">', 1)[1])
        self.assertEqual(self.world.read_text(encoding="utf8"), self.map_html)

    def test_url_delimiters_and_non_ascii_names_stay_local(self):
        sibling = self.root / "Карта #1 & 50%.html"
        sibling.write_text(self.map_html, encoding="utf8")
        key = editor.paired_page(self.out, sibling)
        link, = Links(editor.document({}, world_name=key)).anchors
        href = link["href"]
        self.assertTrue(href.startswith("./"))
        self.assertFalse(any(c in href for c in " #&:"))
        self.assertEqual(unquote(href), "./" + sibling.name)

    def test_wrong_target_fails_before_asset_work_or_overwriting_model(self):
        wrong = self.root / "other.html"
        wrong.write_text("<title>Other editor</title>", encoding="utf8")
        sub = self.root / "nested"
        sub.mkdir()
        (sub / self.world.name).write_text(self.map_html, encoding="utf8")
        self.out.write_text("keep", encoding="utf8")
        pairs = [(self.out, self.root / "missing.html"), (self.out, wrong),
                 (self.root / "index.html", self.world), (self.out, self.out),
                 (self.out, sub / self.world.name)]
        with patch.object(editor, "catalogue") as catalogue, contextlib.redirect_stderr(io.StringIO()):
            for output, world in pairs:
                with self.subTest(output=output, world=world), self.assertRaises(SystemExit) as error:
                    editor.main(["--out", str(output), "--world-page", str(world)])
                self.assertEqual(error.exception.code, 2)
            catalogue.assert_not_called()
        self.assertEqual(self.out.read_text(encoding="utf8"), "keep")


if __name__ == "__main__":
    unittest.main()
