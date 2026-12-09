#!/usr/bin/env python3
"""Sets the build version of a fork release, in the working tree only.

Upstream version X.Y.Z and fork revision n (0-99) become X.Y.(Z*100+n), so
the updater's major.minor.patch ordering holds. People see X.Y.Z.NNN. The
changed Cargo.toml and Cargo.lock are for the build and are never committed.

    python3 packaging/fork-version.py REVISION [--root DIR] [--dry-run] [--display]

Prints the build version, or with --display the version people see.
"""
import argparse
import re
from pathlib import Path
import sys

sys.dont_write_bytecode = True

MAX_REVISION = 99


def build_version(upstream, revision):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", upstream)
    if not match:
        raise ValueError(f"upstream version must be X.Y.Z, not {upstream!r}")
    major, minor, patch = match.groups()
    if int(patch) >= 100:
        raise ValueError(f"{upstream} already carries a fork revision")
    if not 0 <= revision <= MAX_REVISION:
        raise ValueError(f"revision must be 0-{MAX_REVISION}, not {revision}")
    return f"{major}.{minor}.{int(patch) * 100 + revision}"


def display_version(build):
    major, minor, patch = build.split(".")
    return f"{major}.{minor}.{int(patch) // 100}.{int(patch) % 100:03d}"


MANIFEST_VERSION = re.compile(r'(\A.*?^\[package\]\n.*?^version = ")([^"]+)(")', re.S | re.M)
LOCK_VERSION = re.compile(r'(^name = "spotifast"\nversion = ")([^"]+)(")', re.M)


def apply(root, revision, write=True):
    root = Path(root)
    manifest = (root / "Cargo.toml").read_text()
    found = MANIFEST_VERSION.match(manifest)
    if not found:
        raise ValueError("no package version in Cargo.toml")
    upstream = found.group(2)
    build = build_version(upstream, revision)
    manifest = MANIFEST_VERSION.sub(lambda m: m.group(1) + build + m.group(3), manifest, count=1)
    lock = (root / "Cargo.lock").read_text()
    lock, count = LOCK_VERSION.subn(lambda m: m.group(1) + build + m.group(3), lock)
    if count != 1:
        raise ValueError("Cargo.lock must list spotifast exactly once")
    if write:
        (root / "Cargo.toml").write_text(manifest)
        (root / "Cargo.lock").write_text(lock)
    return build


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("revision", type=int)
    parser.add_argument("--root", default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--display", action="store_true", help="print the X.Y.Z.NNN display version instead")
    arguments = parser.parse_args()
    try:
        build = apply(arguments.root, arguments.revision, write=not arguments.dry_run)
        print(display_version(build) if arguments.display else build)
    except ValueError as error:
        sys.exit(f"fork-version: {error}")


if __name__ == "__main__":
    main()
