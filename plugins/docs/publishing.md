# Publishing a plugin

Spotifast has a plugin catalog: the Plugins page (sidebar, under Search) lists what
[`plugins/index.json`](../index.json) offers, installs a plugin with one click
and offers an update when an entry's version is newer than the installed one.
The exact format of the index and of the zip files is in
[CATALOG.md](../CATALOG.md); this page is the author's checklist.

## Before you publish

- `plugin.toml` has a real `name`, `description`, `author` and a `version`
  you will bump for every release (dotted numbers such as `1.2.3`; the
  catalog compares them). A version is at most 40 characters of letters,
  digits, `.`, `+` and `-`: it ends up in file names and URLs.
- The folder name equals the `id` (lowercase letters, digits, `-`, `_`; at
  most 64).
- It works after Plugins page, Reload, and again after a restart.
- It declares only the network hosts it needs. The owner sees them and must
  approve them; every install or update from the catalog asks again.
- It keeps its state in `spotifast.storage` and `spotifast.settings`, which
  live outside the plugin folder, so an update (which replaces the whole
  folder) does not lose the owner's data.

## Option 1: put the plugin in this repository

Open a pull request that adds your folder as `plugins/<id>/`. On release, the
workflow packs every folder in `plugins/` that has a `plugin.toml`, uploads
`<id>-<version>.zip` to the release and updates `plugins/index.json`. You do
not edit the index yourself.

Plugins in this folder also ship in the release zip as the starter set: the
first time Spotifast runs, each plugin folder that the plugins folder does not
have yet is copied over, once, switched off until the owner enables it. Updates after that come through the catalog.
Bump `version` whenever the files change, or the catalog will not offer the
new files.

## Option 2: host the zip yourself and list it

Add an entry to `plugins/index.json` in a pull request. You need a zip and an
`https` URL it can be downloaded from.

Build the zip with `plugin.toml` at the top level of the archive, next to
your Lua files (no wrapping folder):

```
cd my-plugin
zip -X -r ../my-plugin-0.1.0.zip .
```

The sha256 is the hash of the zip exactly as downloaded:

```
sha256sum my-plugin-0.1.0.zip
```

Then add an entry:

```json
{
  "id": "my-plugin",
  "name": "My plugin",
  "version": "0.1.0",
  "author": "Your Name",
  "description": "What it does, in a sentence.",
  "icon": "https://raw.githubusercontent.com/you/repo/main/plugins/my-plugin/icon.png",
  "url": "https://example.com/downloads/my-plugin-0.1.0.zip",
  "sha256": "<64 hex digits>"
}
```

`icon` is optional: a `png` or `jpeg` on the same host as the catalog's
`index.json`. `packaging/plugin-index.py` fills it in from the `icon` file
named in a plugin's `plugin.toml`.

The `version` in the entry must equal the `version` in the zip's
`plugin.toml`, and the zip must contain that `id`. Entries for plugins that
are not in this repository are never removed by the release workflow. To
release an update, publish a new zip, then change `version`, `url` and
`sha256` in the entry.

`packaging/plugin-index.py` is the helper the release workflow uses; it builds
reproducible zips (stored, sorted, fixed timestamps) and can be run locally:

```
python3 packaging/plugin-index.py --plugins plugins --out out \
    --index plugins/index.json --repo OWNER/NAME --tag vX.Y.Z
```

## What the installer refuses

Spotifast refuses a download that does not hash to `sha256`, is larger than
4 MiB, does not unpack to at most 16 MiB (4 MiB per file, 256 files, 8 levels
deep), holds a link, an encrypted file, a duplicate name, or a path with `..`,
an absolute path, a drive letter, a backslash, a stream (`:`) or a Windows
device name, or contains another plugin id or version than the entry names, or
no entry file. A failed install or update leaves the installed version as it
was.

An install never replaces a folder the owner put in the plugins folder by hand
(the name is compared without regard to letter case): only a plugin that came
from the catalog is updated in place.

## Limitations to mention to your users

- Plugin mini-player windows are drawn for Winamp-style skins only, not for
  WMP skins.
- Plugin pages use a generic sidebar icon, and a plugin can toggle its mini
  window only from its own code (a page, panel, shortcut or button).
- Image drawing is limited to the current cover and Spotify's artwork hosts.
