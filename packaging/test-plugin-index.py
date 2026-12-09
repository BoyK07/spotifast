import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location("plugin_index", Path(__file__).with_name("plugin-index.py"))
plugin_index = importlib.util.module_from_spec(spec)
spec.loader.exec_module(plugin_index)

REPO = "BoyK07/spotifast"


def manifest(plugin_id, version, name=None):
    return (
        f'id = "{plugin_id}"\nname = "{name or plugin_id.title()}"\nversion = "{version}"\n'
        f'author = "A"\ndescription = "D"\napi_version = 1\nentry = "main.lua"\n'
    )


class PluginIndexTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.plugins = self.root / "plugins"
        self.out = self.root / "out"
        self.index = self.plugins / "index.json"

    def tearDown(self):
        self.directory.cleanup()

    def plugin(self, plugin_id, version, files=None):
        folder = self.plugins / plugin_id
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "plugin.toml").write_text(manifest(plugin_id, version))
        (folder / "main.lua").write_text("-- " + version)
        for name, text in (files or {}).items():
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            (folder / name).write_text(text)

    def run_update(self, tag="v1.0.0"):
        return plugin_index.update(self.plugins, self.out, self.index, REPO, tag)

    def entries(self):
        root = json.loads(self.index.read_text())
        self.assertEqual(root["format"], 1)
        return {entry["id"]: entry for entry in root["plugins"]}

    def test_every_plugin_gets_a_zip_and_a_complete_entry(self):
        self.plugin("hello", "0.1.0", {"assets/a.txt": "a"})
        self.assertEqual(self.run_update(), ["hello"])
        entry = self.entries()["hello"]
        self.assertEqual(
            sorted(entry),
            ["author", "description", "id", "name", "sha256", "url", "version"],
        )
        self.assertEqual(entry["name"], "Hello")
        self.assertEqual(
            entry["url"], f"https://github.com/{REPO}/releases/download/v1.0.0/hello-0.1.0.zip"
        )
        data = (self.out / "hello-0.1.0.zip").read_bytes()
        self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest())
        with zipfile.ZipFile(self.out / "hello-0.1.0.zip") as archive:
            self.assertEqual(
                archive.namelist(), ["assets/a.txt", "main.lua", "plugin.toml"]
            )

    def test_a_plugin_with_an_icon_file_gets_an_icon_url(self):
        self.plugin("pretty", "1.0.0", {"icon.png": "x"})
        (self.plugins / "pretty" / "plugin.toml").write_text(
            manifest("pretty", "1.0.0") + 'icon = "icon.png"' + chr(10)
        )
        self.plugin("plain", "1.0.0")
        self.run_update()
        by_id = self.entries()
        self.assertEqual(
            by_id["pretty"]["icon"],
            f"https://raw.githubusercontent.com/{REPO}/v1.0.0/plugins/pretty/icon.png",
        )
        self.assertNotIn("icon", by_id["plain"])

    def test_the_same_files_always_make_the_same_zip(self):
        self.plugin("hello", "0.1.0", {"b.txt": "b", "a.txt": "a"})
        first = plugin_index.pack(self.plugins / "hello")
        (self.plugins / "hello" / "a.txt").touch()
        self.assertEqual(plugin_index.pack(self.plugins / "hello"), first)

    def test_unchanged_plugins_keep_their_entry_and_download(self):
        self.plugin("hello", "0.1.0")
        self.run_update("v1.0.0")
        before = self.entries()["hello"]
        self.assertEqual(self.run_update("v1.1.0"), [])
        self.assertEqual(self.entries()["hello"], before)
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), ["hello-0.1.0.zip"])

    def test_a_new_version_gets_a_new_download_from_this_release(self):
        self.plugin("hello", "0.1.0")
        self.run_update("v1.0.0")
        self.plugin("hello", "0.2.0")
        self.assertEqual(self.run_update("v1.1.0"), ["hello"])
        entry = self.entries()["hello"]
        self.assertEqual(entry["version"], "0.2.0")
        self.assertTrue(entry["url"].endswith("/v1.1.0/hello-0.2.0.zip"))

    def test_changed_files_under_the_same_version_get_a_new_hash(self):
        self.plugin("hello", "0.1.0")
        self.run_update("v1.0.0")
        old = self.entries()["hello"]["sha256"]
        (self.plugins / "hello" / "main.lua").write_text("-- edited")
        self.assertEqual(self.run_update("v1.1.0"), ["hello"])
        self.assertNotEqual(self.entries()["hello"]["sha256"], old)

    def test_community_entries_stay_and_vanished_own_plugins_go(self):
        community = {
            "id": "neko",
            "name": "Neko",
            "version": "2.0.0",
            "author": "Someone",
            "description": "",
            "url": "https://example.com/neko-2.0.0.zip",
            "sha256": "f" * 64,
        }
        gone = {
            "id": "gone",
            "name": "Gone",
            "version": "1.0.0",
            "author": "",
            "description": "",
            "url": f"https://github.com/{REPO}/releases/download/v0.9.0/gone-1.0.0.zip",
            "sha256": "e" * 64,
        }
        self.plugins.mkdir(parents=True)
        self.index.write_text(json.dumps({"format": 1, "plugins": [gone, community]}))
        self.plugin("hello", "0.1.0")
        self.run_update()
        entries = self.entries()
        self.assertEqual(sorted(entries), ["hello", "neko"])
        self.assertEqual(entries["neko"], community)

    def test_hidden_files_and_the_index_itself_are_not_packed(self):
        self.plugin("hello", "0.1.0", {".secret": "s", "sub/.also": "s"})
        self.run_update()
        with zipfile.ZipFile(self.out / "hello-0.1.0.zip") as archive:
            self.assertEqual(archive.namelist(), ["main.lua", "plugin.toml"])

    def test_a_folder_that_does_not_match_its_id_is_an_error(self):
        self.plugin("hello", "0.1.0")
        (self.plugins / "hello" / "plugin.toml").write_text(manifest("other", "0.1.0"))
        with self.assertRaisesRegex(ValueError, "must match the id"):
            self.run_update()

    def test_a_bad_catalog_format_is_not_overwritten(self):
        self.plugins.mkdir(parents=True)
        self.index.write_text(json.dumps({"format": 9, "plugins": []}))
        self.plugin("hello", "0.1.0")
        with self.assertRaisesRegex(ValueError, "unsupported catalog format"):
            self.run_update()

    def test_a_version_that_could_leave_the_output_folder_is_refused(self):
        for version in ["../../escaped", "1.0/0", "1 0", "x" * 41]:
            self.plugin("hello", "0.1.0")
            (self.plugins / "hello" / "plugin.toml").write_text(manifest("hello", version))
            with self.assertRaisesRegex(ValueError, "invalid version"):
                self.run_update()
            self.assertEqual(list(self.out.glob("**/*.zip")) if self.out.exists() else [], [])

    def test_the_shipped_catalog_is_valid_for_the_current_plugins(self):
        repo = Path(__file__).resolve().parent.parent
        root = json.loads((repo / "plugins" / "index.json").read_text())
        self.assertEqual(root["format"], 1)
        for entry in root["plugins"]:
            self.assertRegex(entry["sha256"], r"^[0-9a-f]{64}$")
            self.assertTrue(entry["url"].startswith("https://"))


if __name__ == "__main__":
    unittest.main()
