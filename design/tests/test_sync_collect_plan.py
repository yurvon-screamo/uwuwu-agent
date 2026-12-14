"""2459: any canvas-node .html (any prefix) is a screen; criterion is the
canvas node in canvas_list (#2394), not the path prefix.

FakeMcp stubs the external Stitch MCP transport; everything else is real.
Run: python3 -m unittest discover -s design/tests -v
"""

import importlib.util
import tempfile
import unittest
from pathlib import Path

SYNC_PATH = Path(__file__).resolve().parents[1] / "sync.py"
_spec = importlib.util.spec_from_file_location("sync", SYNC_PATH)
sync = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sync)


class FakeMcp:
    """Stitch MCP stand: canvas_list + recursive file_list over a fixed tree."""

    NODES = [
        {"sourceUri": "html/CompactChat190.html", "title": "Compact190",
         "etag": "e1", "width": 190, "height": 400},
        {"sourceUri": "screens/Y/index.html", "title": "Y",
         "etag": "e2", "width": 1280, "height": 800},
        {"sourceUri": "components/Z.html", "title": "Znode",
         "etag": "e3", "width": 300, "height": 100},
        {"sourceUri": "newprefix/Gen.html", "title": "Gen",
         "etag": "e4", "width": 640, "height": 480},
        {"sourceUri": "docs/README.md", "title": "doc", "etag": "e5"},
        {"sourceUri": "images/pic.png", "title": "img", "etag": "e6"},
        {"sourceUri": "html/NoVfs.html", "title": "NoVfs", "etag": "e7"},
        "not-a-dict",
        {"title": "no-uri"},
    ]
    TREE = {
        "": [("html", True), ("screens", True), ("components", True),
             ("newprefix", True), ("docs", True), ("images", True),
             ("other", True), ("tailwind.config.js", False)],
        "html": [("html/CompactChat190.html", False),
                 ("html/old-variant.html", False)],
        "screens": [("screens/Y", True), ("screens/Old", True)],
        "screens/Y": [("screens/Y/index.html", False)],
        "screens/Old": [("screens/Old/index.html", False)],
        "components": [("components/Footer.html", False),
                       ("components/Z.html", False)],
        "newprefix": [("newprefix/Gen.html", False)],
        "docs": [("docs/README.md", False)],
        "images": [("images/pic.png", False)],
        "other": [("other/Thing.html", False), ("other/readme.md", False)],
    }

    def call(self, method, args):
        if method == "canvas_list":
            return {"nodes": self.NODES}
        if method == "file_list":
            directory = args.get("directoryPath", "")
            return {"fileEntries": [
                {"path": path, "isDirectory": is_dir}
                for path, is_dir in self.TREE.get(directory, [])]}
        raise AssertionError(f"unexpected MCP method {method}")


def collect(only=""):
    return sync.collect_plan(FakeMcp(), "project", only)


def screen_uris(screens):
    return [s["sourceUri"] for s in screens]


class CollectPlanCanvasCriterionTest(unittest.TestCase):
    def test_html_node_is_rendered(self):
        # Arrange / Act
        screens, _downloads, _canvas = collect()
        # Assert: html/CompactChat190.html (foilcap#2404 incident shape)
        self.assertIn("html/CompactChat190.html", screen_uris(screens))

    def test_screens_node_still_rendered(self):
        screens, _downloads, _canvas = collect()
        self.assertIn("screens/Y/index.html", screen_uris(screens))

    def test_node_with_unseen_prefix_is_rendered(self):
        screens, _downloads, _canvas = collect()
        self.assertIn("newprefix/Gen.html", screen_uris(screens))

    def test_components_node_is_rendered(self):
        screens, _downloads, _canvas = collect()
        self.assertIn("components/Z.html", screen_uris(screens))

    def test_canvas_node_metadata_reaches_screen(self):
        screens, _downloads, _canvas = collect()
        self.assertIn("html/CompactChat190.html", screen_uris(screens))
        screen = next(s for s in screens
                      if s["sourceUri"] == "html/CompactChat190.html")
        self.assertEqual(screen["width"], 190)
        self.assertEqual(screen["etag"], "e1")

    def test_non_html_nodes_are_not_screens(self):
        screens, _downloads, canvas_uris = collect()
        self.assertNotIn("docs/README.md", screen_uris(screens))
        self.assertNotIn("images/pic.png", screen_uris(screens))
        self.assertNotIn("docs/README.md", canvas_uris)

    def test_node_without_vfs_file_is_not_rendered(self):
        # Pre-existing behaviour, named NOTICED in the task plan.
        screens, _downloads, canvas_uris = collect()
        self.assertNotIn("html/NoVfs.html", screen_uris(screens))
        self.assertIn("html/NoVfs.html", canvas_uris)


class CollectPlanIgnoredAndMirroredTest(unittest.TestCase):
    def test_non_canvas_html_under_html_is_ignored_and_not_downloaded(self):
        screens, downloads, _canvas = collect()
        self.assertNotIn("html/old-variant.html", screen_uris(screens))
        self.assertNotIn("html/old-variant.html", downloads)

    def test_non_canvas_html_under_screens_is_ignored_and_not_downloaded(self):
        screens, downloads, _canvas = collect()
        self.assertNotIn("screens/Old/index.html", screen_uris(screens))
        self.assertNotIn("screens/Old/index.html", downloads)

    def test_non_canvas_components_html_is_mirrored_not_rendered(self):
        screens, downloads, _canvas = collect()
        self.assertIn("components/Footer.html", downloads)
        self.assertNotIn("components/Footer.html", screen_uris(screens))

    def test_non_canvas_html_outside_screen_prefixes_is_mirrored(self):
        screens, downloads, _canvas = collect()
        self.assertIn("other/Thing.html", downloads)
        self.assertNotIn("other/Thing.html", screen_uris(screens))

    def test_non_html_files_are_mirrored(self):
        _screens, downloads, _canvas = collect()
        self.assertIn("tailwind.config.js", downloads)
        self.assertIn("docs/README.md", downloads)


class OnlyFilterTest(unittest.TestCase):
    def test_only_filters_screens_but_keeps_full_canvas_set(self):
        screens, _downloads, canvas_uris = collect(only="CompactChat")
        self.assertEqual(screen_uris(screens), ["html/CompactChat190.html"])
        self.assertIn("screens/Y/index.html", canvas_uris)


class PruneManifestTest(unittest.TestCase):
    OLD = {
        "html/CompactChat190.html": {"x": 1},
        "html/Orphan.html": {"x": 2},
        "screens/Old/index.html": {"x": 3},
        "components/Gone.html": {"x": 4},
        "newprefix/Gone.html": {"x": 5},
        "tailwind.config.js": {"x": 6},
        "docs/README.md": {"x": 7},
    }

    def prune(self, only=""):
        _screens, _downloads, canvas_uris = collect(only=only)
        return sync.prune_manifest(dict(self.OLD), canvas_uris)

    def test_html_orphan_is_pruned(self):
        self.assertNotIn("html/Orphan.html", self.prune())

    def test_screens_orphan_is_pruned(self):
        self.assertNotIn("screens/Old/index.html", self.prune())

    def test_any_prefix_html_orphan_is_pruned(self):
        pruned = self.prune()
        self.assertNotIn("components/Gone.html", pruned)
        self.assertNotIn("newprefix/Gone.html", pruned)

    def test_canvas_entries_survive_prune(self):
        self.assertIn("html/CompactChat190.html", self.prune())

    def test_non_html_entries_survive_prune(self):
        pruned = self.prune()
        self.assertIn("tailwind.config.js", pruned)
        self.assertIn("docs/README.md", pruned)

    def test_only_run_prune_keeps_other_canvas_entries(self):
        _screens, _downloads, canvas_uris = collect(only="CompactChat")
        pruned = sync.prune_manifest(
            {**dict(self.OLD), "screens/Y/index.html": {"x": 8}}, canvas_uris)
        self.assertIn("screens/Y/index.html", pruned)
        self.assertNotIn("html/Orphan.html", pruned)


class BuildJobsTest(unittest.TestCase):
    def test_html_screen_png_sits_next_to_html_and_unchanged_is_skipped(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            html = out / "html" / "CompactChat190.html"
            html.parent.mkdir(parents=True)
            html.write_text("<html>compact</html>", encoding="utf-8")
            png = out / "html" / "CompactChat190.png"
            png.write_bytes(b"\x89PNG")
            screens = [{"sourceUri": "html/CompactChat190.html",
                        "title": "Compact190", "etag": "e1",
                        "width": 190, "height": 400, "canvasNode": True}]
            old = {"html/CompactChat190.html": {
                "htmlSha256": sync.hashlib.sha256(
                    html.read_bytes()).hexdigest()}}
            new_manifest = {}

            jobs, skipped = sync.build_jobs(
                screens, out, old, new_manifest, force=False, no_render=False)

            self.assertEqual(jobs, [])
            self.assertEqual(skipped, 1)
            entry = new_manifest["html/CompactChat190.html"]
            self.assertEqual(entry["png"], "html/CompactChat190.png")

    def test_changed_html_screen_yields_one_render_job_next_to_html(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            html = out / "html" / "CompactChat190.html"
            html.parent.mkdir(parents=True)
            html.write_text("<html>compact v2</html>", encoding="utf-8")
            screens = [{"sourceUri": "html/CompactChat190.html",
                        "title": "Compact190", "etag": "e1",
                        "width": 190, "height": 400, "canvasNode": True}]
            # Old sha is stale and no PNG exists yet: the screen changed.
            old = {"html/CompactChat190.html": {"htmlSha256": "stale"}}
            new_manifest = {}

            jobs, skipped = sync.build_jobs(
                screens, out, old, new_manifest, force=False, no_render=False)

            self.assertEqual(skipped, 0)
            self.assertEqual(len(jobs), 1)
            uri, html_path, png_path, width, height = jobs[0]
            self.assertEqual(uri, "html/CompactChat190.html")
            self.assertEqual(html_path, html)
            self.assertEqual(png_path, out / "html" / "CompactChat190.png")
            self.assertEqual((width, height), (190, 400))
            entry = new_manifest["html/CompactChat190.html"]
            self.assertEqual(entry["png"], "html/CompactChat190.png")
            self.assertEqual(entry["htmlSha256"],
                             sync.hashlib.sha256(
                                 html.read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
