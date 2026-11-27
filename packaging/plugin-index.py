#!/usr/bin/env python3
"""Packs the plugins of this repository and keeps the plugin catalog current.

    python3 packaging/plugin-index.py --plugins plugins --out DIR \
        --index plugins/index.json --repo OWNER/NAME --tag vX.Y.Z

Every folder of PLUGINS with a plugin.toml becomes `<id>-<version>.zip` (the
files of the folder at the top level of the archive, stored, in a fixed
order and with fixed timestamps, so the same files always give the same
sha256). A plugin whose catalog entry already has the same version and
sha256 keeps its entry; a new or changed one gets a zip in OUT and an entry
pointing at that zip as a download of release TAG. Entries for plugins that
are not in this repository (added by the community) are left alone; an entry
that points into this repository's releases but names a plugin that no
longer exists is dropped. The format is described in plugins/CATALOG.md.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib
import zipfile

sys.dont_write_bytecode = True

FORMAT = 1
ID = re.compile(r"[a-z0-9][a-z0-9_-]{0,63}")
VERSION = re.compile(r"[0-9A-Za-z.+-]{1,40}")
FIXED_TIME = (1980, 1, 1, 0, 0, 0)


def read_manifest(folder):
    manifest = tomllib.loads((folder / "plugin.toml").read_text(encoding="utf-8"))
    for key in ("id", "name", "version"):
        if not isinstance(manifest.get(key), str) or not manifest[key].strip():
            raise ValueError(f"{folder.name}: plugin.toml needs a {key}")
    if not VERSION.fullmatch(manifest["version"]):
        raise ValueError(f"{folder.name}: invalid version {manifest['version']!r}")
    if not ID.fullmatch(manifest["id"]):
        raise ValueError(f"{folder.name}: invalid id {manifest['id']!r}")
    if manifest["id"] != folder.name:
        raise ValueError(f"{folder.name}: the folder name must match the id {manifest['id']!r}")
    return manifest


def plugin_files(folder):
    """The files of a plugin folder, sorted, without hidden ones."""
    found = []
    for path in sorted(folder.rglob("*")):
        relative = path.relative_to(folder)
        if path.is_symlink():
            raise ValueError(f"{path}: links are not allowed in a plugin")
        if path.is_file() and not any(part.startswith(".") for part in relative.parts):
            found.append((relative.as_posix(), path))
    return found


def pack(folder):
    """The bytes of the plugin's zip; identical for identical files."""
    import io

    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
        for name, path in plugin_files(folder):
            info = zipfile.ZipInfo(name, FIXED_TIME)
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())
    return buffer.getvalue()


def load_index(path):
    if not path.exists():
        return []
    root = json.loads(path.read_text(encoding="utf-8"))
    if root.get("format") != FORMAT:
        raise ValueError(f"{path}: unsupported catalog format {root.get('format')!r}")
    return list(root.get("plugins", []))


def usable_icon(folder, icon):
    """Whether `icon` names a png or jpeg file inside `folder` (no `..`, no absolute path)."""
    if not isinstance(icon, str) or not icon or icon.startswith("/") or "\\" in icon or ":" in icon:
        return False
    if ".." in icon.split("/") or not icon.lower().endswith((".png", ".jpg", ".jpeg")):
        return False
    return (folder / icon).is_file()


def update(plugins, out, index, repo, tag):
    """Writes the changed zips to `out` and the index; returns the ids that changed."""
    own_prefix = f"https://github.com/{repo}/"
    folders = {}
    for folder in sorted(plugins.iterdir()):
        if folder.is_dir() and (folder / "plugin.toml").is_file():
            folders[folder.name] = folder
    existing = load_index(index)
    kept = [
        entry
        for entry in existing
        if entry.get("id") not in folders
        and not str(entry.get("url", "")).startswith(own_prefix)
    ]
    previous = {entry.get("id"): entry for entry in existing}
    changed = []
    entries = []
    for plugin_id, folder in folders.items():
        manifest = read_manifest(folder)
        data = pack(folder)
        sha256 = hashlib.sha256(data).hexdigest()
        old = previous.get(plugin_id)
        if (
            old
            and old.get("version") == manifest["version"]
            and old.get("sha256") == sha256
            and str(old.get("url", "")).startswith(own_prefix)
        ):
            entry = dict(old)
        else:
            name = f"{plugin_id}-{manifest['version']}.zip"
            out.mkdir(parents=True, exist_ok=True)
            (out / name).write_bytes(data)
            changed.append(plugin_id)
            icon = manifest.get("icon")
            entry = {
                "id": plugin_id,
                "name": manifest["name"],
                "version": manifest["version"],
                "author": manifest.get("author", ""),
                "description": manifest.get("description", ""),
                "url": f"{own_prefix}releases/download/{tag}/{name}",
                "sha256": sha256,
            }
            if usable_icon(folder, icon):
                entry["icon"] = f"https://raw.githubusercontent.com/{repo}/{tag}/plugins/{plugin_id}/{icon}"
        entries.append(entry)
    entries = sorted(entries + kept, key=lambda entry: entry["id"])
    text = json.dumps({"format": FORMAT, "plugins": entries}, indent=2, ensure_ascii=False) + "\n"
    index.parent.mkdir(parents=True, exist_ok=True)
    index.write_text(text, encoding="utf-8", newline="\n")
    return changed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--plugins", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--index", type=Path, required=True)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--tag", required=True)
    args = parser.parse_args()
    changed = update(args.plugins, args.out, args.index, args.repo, args.tag)
    print("changed:", ", ".join(changed) if changed else "none")


if __name__ == "__main__":
    main()
