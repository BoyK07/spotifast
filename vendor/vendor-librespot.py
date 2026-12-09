#!/usr/bin/env python3
"""Recreates vendor/librespot-{audio,connect,core,metadata,oauth,playback,protocol}.

Usage: vendor-librespot.py <librespot checkout at the pinned revision>

Exports those crates from the checkout's HEAD, applies
vendor/librespot-dj.patch, and rewrites each Cargo.toml the way `cargo vendor`
does: workspace-inherited fields become literals and `path = "../..."`
dependencies lose their path, so they resolve through [patch.crates-io].
"""
import io
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

CRATES = ("audio", "connect", "core", "metadata", "oauth", "playback", "protocol")
ROOT = pathlib.Path(__file__).resolve().parent
PACKAGE = {
    "rust-version": '"1.85"',
    "license": '"MIT"',
    "repository": '"https://github.com/librespot-org/librespot"',
    "edition": '"2024"',
}
LINTS = '[lints.clippy]\nredundant_closure_for_method_calls = "warn"\n'


def main(checkout):
    patch = (ROOT / "librespot-dj.patch").read_bytes()
    archive = subprocess.run(
        ["git", "-C", checkout, "archive", "HEAD", *CRATES], check=True, capture_output=True
    ).stdout
    readmes = {}
    for crate in CRATES:
        folder = ROOT / f"librespot-{crate}"
        if (folder / "README.md").exists():
            readmes[crate] = (folder / "README.md").read_bytes()
        shutil.rmtree(folder, ignore_errors=True)
    # Outside this repository, or git apply skips the files it finds.
    staging = pathlib.Path(tempfile.mkdtemp())
    tarfile.open(fileobj=io.BytesIO(archive)).extractall(staging, filter="data")
    subprocess.run(
        ["git", "apply", "--no-index", "-"],
        input=patch, check=True, cwd=staging,
    )
    for crate in CRATES:
        manifest = staging / crate / "Cargo.toml"
        text = manifest.read_text()
        for key, value in PACKAGE.items():
            text = text.replace(f"{key}.workspace = true", f"{key} = {value}")
        text = text.replace("[lints]\nworkspace = true", LINTS.rstrip("\n"))
        text = re.sub(r', path = "\.\./[a-z]+"', "", text)
        manifest.write_text(text)
        shutil.move(str(staging / crate), str(ROOT / f"librespot-{crate}"))
        if crate in readmes:
            (ROOT / f"librespot-{crate}" / "README.md").write_bytes(readmes[crate])
    shutil.rmtree(staging)


if __name__ == "__main__":
    main(sys.argv[1])
