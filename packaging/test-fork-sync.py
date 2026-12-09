import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location("fork_sync", Path(__file__).with_name("fork-sync.py"))
fork_sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fork_sync)

MANIFEST = '[package]\nname = "spotifast"\nversion = "{}"\nedition = "2024"\n'


def git(repo, *args):
    env = {
        "GIT_AUTHOR_NAME": "Upstream", "GIT_AUTHOR_EMAIL": "up@example.com",
        "GIT_COMMITTER_NAME": "Upstream", "GIT_COMMITTER_EMAIL": "up@example.com",
        "PATH": os.environ["PATH"], "HOME": str(repo),
    }
    done = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, env=env)
    if done.returncode != 0:
        raise AssertionError(done.stderr)
    return done.stdout.strip()


def commit(repo, files, message, tag=None):
    for name, text in files.items():
        (Path(repo) / name).write_text(text)
    git(repo, "add", "-A")
    git(repo, "commit", "-m", message)
    if tag:
        git(repo, "tag", "-a", tag, "-m", tag)


class ForkSyncTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        base = Path(self.directory.name)
        self.upstream = base / "upstream"
        self.fork = base / "fork"
        self.upstream.mkdir()
        git(self.upstream, "init", "-b", "main")
        commit(self.upstream, {"Cargo.toml": MANIFEST.format("0.1.0"), "README.md": "one\n"}, "release 0.1.0", "v0.1.0")
        git(base, "clone", str(self.upstream), str(self.fork))
        git(self.fork, "remote", "rename", "origin", "upstream")
        commit(self.fork, {"plugins.txt": "fork file\n"}, "fork work")

    def tearDown(self):
        self.directory.cleanup()

    def upstream_release(self, version, files=None, tag=None):
        files = {"Cargo.toml": MANIFEST.format(version), **(files or {})}
        commit(self.upstream, files, f"release {version}", tag or f"v{version}")

    def sync(self, released=(), bump=False, merge=True):
        return fork_sync.sync(self.fork, "main", "upstream", list(released), bump, merge)

    def head(self):
        return git(self.fork, "rev-parse", "HEAD")

    def test_new_upstream_stable_tag_is_merged_with_a_fork_authored_merge_commit(self):
        self.upstream_release("0.1.1", {"upstream.txt": "new\n"})
        before = self.head()
        result = self.sync()
        self.assertEqual(
            (result["action"], result["upstream_tag"], result["revision"], result["merged"]),
            ("release", "v0.1.1", "0", "true"),
        )
        self.assertEqual(result["head"], self.head())
        self.assertEqual(git(self.fork, "rev-parse", "HEAD^1"), before)
        self.assertEqual(len(git(self.fork, "rev-list", "--parents", "-n1", "HEAD").split()), 3)
        self.assertEqual(
            git(self.fork, "log", "-1", "--format=%an <%ae>|%cn <%ce>"),
            "BoyK07 <boy.krijnen@kpnmail.nl>|BoyK07 <boy.krijnen@kpnmail.nl>",
        )
        self.assertEqual(git(self.fork, "log", "-1", "--format=%s"), "Merge upstream v0.1.1")
        self.assertTrue((self.fork / "upstream.txt").exists() and (self.fork / "plugins.txt").exists())

    def test_nothing_new_leaves_the_branch_untouched(self):
        self.upstream_release("0.1.1")
        self.sync()
        head = self.head()
        result = self.sync(["v0.1.100"])
        self.assertEqual(result, {"action": "none", "upstream_tag": "v0.1.1", "upstream_version": "0.1.1"})
        self.assertEqual(self.head(), head)

    def test_bump_releases_the_next_fork_revision_without_a_merge(self):
        self.upstream_release("0.1.1")
        self.sync()
        head = self.head()
        result = self.sync(["v0.1.100", "v0.1.101"], bump=True)
        self.assertEqual((result["action"], result["revision"], result["merged"]), ("release", "2", "false"))
        self.assertEqual(self.head(), head)

    def test_bump_does_not_hold_back_a_newer_upstream_version(self):
        self.upstream_release("0.1.1")
        self.sync()
        self.upstream_release("0.2.0")
        result = self.sync(["v0.1.100"], bump=True)
        self.assertEqual((result["upstream_tag"], result["revision"], result["merged"]), ("v0.2.0", "0", "true"))

    def test_no_merge_releases_the_newest_tag_the_branch_holds_and_leaves_newer_ones(self):
        self.upstream_release("0.1.1")
        self.sync()
        self.upstream_release("0.2.0")
        head = self.head()
        result = self.sync(merge=False)
        self.assertEqual(
            (result["action"], result["upstream_tag"], result["revision"], result["merged"]),
            ("release", "v0.1.1", "0", "false"),
        )
        self.assertEqual(self.head(), head)
        self.assertEqual(self.sync(["v0.1.100"], merge=False)["action"], "none")

    def test_no_merge_without_any_held_tag_is_refused(self):
        git(self.fork, "checkout", "-q", "--orphan", "lone")
        commit(self.fork, {"Cargo.toml": MANIFEST.format("0.1.0")}, "unrelated")
        git(self.fork, "branch", "-M", "lone", "main")
        with self.assertRaises(fork_sync.SyncError):
            self.sync(merge=False)

    def test_a_merged_but_unreleased_tag_is_built_again_without_a_second_merge(self):
        self.upstream_release("0.1.1")
        self.sync()
        head = self.head()
        result = self.sync()
        self.assertEqual((result["action"], result["revision"], result["merged"]), ("release", "0", "false"))
        self.assertEqual(self.head(), head)

    def test_a_conflicting_merge_is_aborted_and_reported(self):
        commit(self.upstream, {"README.md": "upstream edit\n"}, "readme upstream")
        self.upstream_release("0.1.1", {"README.md": "upstream edit two\n"})
        commit(self.fork, {"README.md": "fork edit\n"}, "readme fork")
        head = self.head()
        with self.assertRaisesRegex(fork_sync.SyncError, r"v0\.1\.1 failed: README\.md") as raised:
            self.sync()
        self.assertEqual(raised.exception.upstream_tag, "v0.1.1")
        self.assertEqual(self.head(), head)
        self.assertEqual(git(self.fork, "status", "--porcelain"), "")
        self.assertFalse((self.fork / ".git" / "MERGE_HEAD").exists())

    def test_prereleases_and_the_forks_own_tags_are_not_upstream_versions(self):
        self.upstream_release("0.2.0-rc1")
        git(self.fork, "tag", "v0.1.100")
        result = self.sync(["v0.1.0"])
        self.assertEqual((result["action"], result["upstream_tag"]), ("none", "v0.1.0"))

    def test_a_branch_that_builds_another_version_than_the_tag_is_refused(self):
        commit(self.fork, {"Cargo.toml": MANIFEST.format("0.1.100")}, "bad version")
        with self.assertRaisesRegex(fork_sync.SyncError, "builds version"):
            self.sync()

    def test_the_revision_limit_is_enforced(self):
        with self.assertRaisesRegex(fork_sync.SyncError, "already has fork revision 99"):
            self.sync(["v0.1.99"], bump=True)

    def test_a_dirty_tree_or_the_wrong_branch_is_refused(self):
        (self.fork / "Cargo.toml").write_text("dirty\n")
        with self.assertRaisesRegex(fork_sync.SyncError, "uncommitted"):
            self.sync()
        git(self.fork, "checkout", "--", "Cargo.toml")
        git(self.fork, "checkout", "-b", "other")
        with self.assertRaisesRegex(fork_sync.SyncError, "expected main"):
            self.sync()

    def test_release_notes_link_upstream_and_carry_no_attribution(self):
        notes = fork_sync.release_notes("v0.17.2", 3, "0.17.2.003", "https://github.com/crmne/spotifast")
        self.assertIn("https://github.com/crmne/spotifast/releases/tag/v0.17.2", notes)
        self.assertIn("fork revision 3", notes)
        self.assertNotRegex(notes.lower(), "claude|generated|co-authored")

    def test_released_tags_decode_to_upstream_versions_and_revisions(self):
        decoded = fork_sync.released_revisions(["v0.17.200", "v0.17.203", "v1.0.7", "junk", "v0.18.0-rc1"])
        self.assertEqual(decoded, {(0, 17, 2): [0, 3], (1, 0, 0): [7]})


if __name__ == "__main__":
    unittest.main()
