#!/usr/bin/env python3
"""Decides which fork release is due and merges the upstream tag it needs.

    python3 packaging/fork-sync.py sync --released-file FILE [--bump] [--no-merge]
        [--repo DIR] [--branch main] [--remote upstream] [--github-output FILE]
    python3 packaging/fork-sync.py notes --upstream-tag TAG --revision N --display VERSION
        [--upstream-url URL]

`sync` fetches the upstream remote's tags into refs/upstream-tags/ (apart from
the fork's own release tags), takes the newest stable one, and, when no fork
release of that upstream version exists, merges it into the checked-out branch
with a merge commit authored by the fork owner. With --bump and nothing new
upstream it plans the next fork revision of the newest released version
instead. With --no-merge it never merges: it takes the newest stable tag the
branch already holds, so upstream versions only arrive through a reviewed pull
request. It never pushes, rebases or rewrites history; a merge that conflicts
is aborted and reported, leaving the branch as it was.

The released file lists the fork's release tags, one per line. Results print
as key=value lines, and are appended to --github-output when given:
action (release|none), upstream_tag, upstream_version, revision, merged, head.
On failure the exit status is 1 and `failure` names the reason.
"""
import argparse
import os
import re
import subprocess
import sys
from pathlib import Path

sys.dont_write_bytecode = True

AUTHOR = {"NAME": "BoyK07", "EMAIL": "boy.krijnen@kpnmail.nl"}
TAG_NAMESPACE = "refs/upstream-tags"
MAX_REVISION = 99
STABLE_TAG = re.compile(r"v(\d+)\.(\d+)\.(\d+)")


class SyncError(Exception):
    def __init__(self, message, upstream_tag=None):
        super().__init__(message)
        self.upstream_tag = upstream_tag


def git(repo, *args, check=True):
    env = dict(os.environ)
    for role in ("AUTHOR", "COMMITTER"):
        for field, value in AUTHOR.items():
            env[f"GIT_{role}_{field}"] = value
    result = subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, env=env
    )
    if check and result.returncode != 0:
        raise SyncError(f"git {' '.join(args)}: {(result.stderr or result.stdout).strip()}")
    return result


def stable_key(tag):
    found = STABLE_TAG.fullmatch(tag)
    return tuple(int(part) for part in found.groups()) if found else None


def released_revisions(tags):
    """The fork's release tags vX.Y.(Z*100+n) as {(X, Y, Z): [n, ...]}; the
    list must hold only the fork's own releases."""
    revisions = {}
    for tag in tags:
        key = stable_key(tag.strip())
        if key is None:
            continue
        major, minor, patch = key
        revisions.setdefault((major, minor, patch // 100), []).append(patch % 100)
    return revisions


def upstream_tags(repo, remote):
    git(repo, "fetch", "--no-tags", "--force", remote, f"+refs/tags/*:{TAG_NAMESPACE}/*")
    listed = git(repo, "for-each-ref", "--format=%(refname:strip=2)", TAG_NAMESPACE).stdout
    tags = [line.strip() for line in listed.splitlines()]
    return sorted((tag for tag in tags if stable_key(tag)), key=stable_key)


def manifest_version(repo):
    text = (Path(repo) / "Cargo.toml").read_text()
    found = re.search(r'^\[package\]\n.*?^version = "([^"]+)"', text, re.S | re.M)
    if not found:
        raise SyncError("no package version in Cargo.toml")
    return found.group(1)


def contains(repo, tag):
    result = git(repo, "merge-base", "--is-ancestor", f"{TAG_NAMESPACE}/{tag}^{{commit}}", "HEAD", check=False)
    return result.returncode == 0


def merge_upstream(repo, tag):
    result = git(
        repo, "merge", "--no-ff", "-m", f"Merge upstream {tag}", f"{TAG_NAMESPACE}/{tag}^{{commit}}",
        check=False,
    )
    if result.returncode == 0:
        return
    conflicts = git(repo, "diff", "--name-only", "--diff-filter=U", check=False).stdout.split()
    git(repo, "merge", "--abort", check=False)
    detail = ", ".join(conflicts) if conflicts else (result.stderr or result.stdout).strip()
    raise SyncError(f"merging upstream {tag} failed: {detail}", tag)


def sync(repo, branch, remote, released, bump, merge=True):
    current = git(repo, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip()
    if current != branch:
        raise SyncError(f"expected {branch} to be checked out, found {current}")
    if git(repo, "status", "--porcelain", "--untracked-files=no").stdout.strip():
        raise SyncError("the working tree has uncommitted changes")
    tags = upstream_tags(repo, remote)
    if not merge:
        tags = [tag for tag in tags if contains(repo, tag)]
    if not tags:
        raise SyncError(f"{remote} has no stable release tags" + ("" if merge else f" that {branch} holds"))
    tag = tags[-1]
    key = stable_key(tag)
    version = ".".join(map(str, key))
    done = released_revisions(released).get(key, [])
    merged = False
    if not done:
        revision = 0
        if not contains(repo, tag):
            merge_upstream(repo, tag)
            merged = True
    elif bump:
        revision = max(done) + 1
        if revision > MAX_REVISION:
            raise SyncError(f"{version} already has fork revision {max(done)}")
    else:
        return {"action": "none", "upstream_tag": tag, "upstream_version": version}
    if manifest_version(repo) != version:
        raise SyncError(f"{branch} builds version {manifest_version(repo)}, not upstream {version}", tag)
    return {
        "action": "release",
        "upstream_tag": tag,
        "upstream_version": version,
        "revision": str(revision),
        "merged": str(merged).lower(),
        "head": git(repo, "rev-parse", "HEAD").stdout.strip(),
    }


def release_notes(upstream_tag, revision, display, upstream_url):
    return (
        f"Spotifast {display}: upstream {upstream_tag}, fork revision {revision}.\n\n"
        f"Upstream release notes: {upstream_url}/releases/tag/{upstream_tag}\n"
    )


def emit(values, output):
    lines = "".join(f"{key}={value}\n" for key, value in values.items())
    sys.stdout.write(lines)
    if output:
        with open(output, "a") as stream:
            stream.write(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("sync")
    run.add_argument("--released-file", type=Path, required=True)
    run.add_argument("--bump", action="store_true")
    run.add_argument("--no-merge", action="store_true")
    run.add_argument("--repo", default=".")
    run.add_argument("--branch", default="main")
    run.add_argument("--remote", default="upstream")
    run.add_argument("--github-output")
    notes = commands.add_parser("notes")
    notes.add_argument("--upstream-tag", required=True)
    notes.add_argument("--revision", type=int, required=True)
    notes.add_argument("--display", required=True)
    notes.add_argument("--upstream-url", default="https://github.com/crmne/spotifast")
    arguments = parser.parse_args()
    if arguments.command == "notes":
        sys.stdout.write(
            release_notes(arguments.upstream_tag, arguments.revision, arguments.display, arguments.upstream_url)
        )
        return
    try:
        released = arguments.released_file.read_text().split()
        emit(
            sync(
                arguments.repo, arguments.branch, arguments.remote, released, arguments.bump,
                merge=not arguments.no_merge,
            ),
            arguments.github_output,
        )
    except SyncError as error:
        emit({"failure": str(error).replace("\n", " ")}, arguments.github_output)
        sys.exit(f"fork-sync: {error}")


if __name__ == "__main__":
    main()
