import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location("fork_version", Path(__file__).with_name("fork-version.py"))
fork_version = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fork_version)

MANIFEST = '[package]\nname = "spotifast"\nversion = "0.17.2"\nedition = "2024"\n\n[dependencies]\nserde = { version = "1" }\n'
LOCK = 'version = 4\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\n\n[[package]]\nname = "spotifast"\nversion = "0.17.2"\ndependencies = []\n'


class ForkVersionTest(unittest.TestCase):
    def tree(self, directory):
        root = Path(directory)
        (root / "Cargo.toml").write_text(MANIFEST)
        (root / "Cargo.lock").write_text(LOCK)
        return root

    def test_upstream_version_and_revision_make_the_build_version(self):
        self.assertEqual(fork_version.build_version("0.17.2", 1), "0.17.201")
        self.assertEqual(fork_version.build_version("0.17.2", 99), "0.17.299")
        self.assertEqual(fork_version.build_version("0.17.2", 0), "0.17.200")
        self.assertEqual(fork_version.build_version("1.0.0", 7), "1.0.7")
        self.assertEqual(fork_version.build_version("0.17.10", 12), "0.17.1012")

    def test_builds_order_by_upstream_version_then_revision(self):
        def key(version):
            return tuple(int(part) for part in version.split("."))

        builds = [fork_version.build_version(*args) for args in [("0.17.2", 1), ("0.17.2", 2), ("0.17.3", 1)]]
        self.assertEqual(builds, sorted(builds, key=key))

    def test_display_version_has_four_numbers(self):
        self.assertEqual(fork_version.display_version("0.17.201"), "0.17.2.001")
        self.assertEqual(fork_version.display_version("0.17.1012"), "0.17.10.012")

    def test_bad_input_is_refused(self):
        for upstream, revision in [("0.17", 1), ("0.17.2-rc1", 1), ("0.17.201", 1), ("0.17.2", -1), ("0.17.2", 100)]:
            with self.assertRaises(ValueError, msg=f"{upstream} {revision}"):
                fork_version.build_version(upstream, revision)

    def test_only_the_package_version_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.tree(directory)
            self.assertEqual(fork_version.apply(root, 3), "0.17.203")
            self.assertEqual((root / "Cargo.toml").read_text(), MANIFEST.replace('version = "0.17.2"', 'version = "0.17.203"'))
            self.assertEqual(
                (root / "Cargo.lock").read_text(),
                LOCK.replace('name = "spotifast"\nversion = "0.17.2"', 'name = "spotifast"\nversion = "0.17.203"'),
            )

    def test_a_dry_run_writes_nothing_and_a_second_apply_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.tree(directory)
            self.assertEqual(fork_version.apply(root, 1, write=False), "0.17.201")
            self.assertEqual((root / "Cargo.toml").read_text(), MANIFEST)
            fork_version.apply(root, 1)
            with self.assertRaises(ValueError):
                fork_version.apply(root, 2)

    def test_the_repository_manifest_is_the_upstream_version(self):
        root = Path(__file__).resolve().parent.parent
        with tempfile.TemporaryDirectory() as directory:
            (Path(directory) / "Cargo.toml").write_text((root / "Cargo.toml").read_text())
            (Path(directory) / "Cargo.lock").write_text((root / "Cargo.lock").read_text())
            build = fork_version.apply(directory, 1)
        self.assertRegex(build, r"^\d+\.\d+\.\d+$")


if __name__ == "__main__":
    unittest.main()
