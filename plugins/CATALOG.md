# Plugin catalog

The Plugins page (sidebar, under Search) lists what `plugins/index.json` in this
repository offers (`https://raw.githubusercontent.com/BoyK07/spotifast/main/plugins/index.json`),
installs it with one click and offers an update when an entry's version is
newer than the installed one. The release workflow regenerates the entries of
the plugins in this folder on every release; entries for plugins that live
elsewhere can be added by hand.

## index.json

```json
{
  "format": 1,
  "plugins": [
    {
      "id": "hello",
      "name": "Hello",
      "version": "0.1.0",
      "author": "BoyK07",
      "description": "Shows a toast with the title of every new track.",
      "url": "https://github.com/BoyK07/spotifast/releases/download/v0.17.201/hello-0.1.0.zip",
      "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
    }
  ]
}
```

| Field | Rules |
|---|---|
| `format` | Always `1`. A file with another value is refused as a whole. |
| `id` | The plugin folder name and the `id` in its `plugin.toml`: lowercase letters, digits, `-` and `_`, at most 64. Unique; the first entry of an id wins. |
| `name` | Shown in the list, at most 100 characters. |
| `version` | Dotted numbers (`1.2.3`, a leading `v` and `-prerelease` are understood). The Update button appears when this is newer than the installed `plugin.toml` version, and it must equal the `version` inside the zip. |
| `author`, `description` | Optional, shown under the name (cut at 400 characters). |
| `icon` | Optional. An `https` URL of a `png` or `jpeg` (at most 1 MB, 1024 x 1024 pixels) on the same host as the catalog's `index.json`; the Plugins page shows it as the plugin's square icon and falls back to the plugin's initials when it is missing or refused. |
| `url` | `https` only: no user name, no port, no spaces or backslashes, at most 2048 characters. Redirects are followed only to `https` URLs. |
| `sha256` | 64 hex digits, the hash of the zip exactly as downloaded. |

An entry that breaks a rule is skipped; the others still load. The index may
be up to 512 KiB and list up to 500 plugins.

## The zip

`plugin.toml` sits at the top level of the archive, next to the Lua files and
assets (no wrapping folder). Spotifast refuses a download that

- does not hash to `sha256`, is larger than 4 MiB, or does not unpack to at
  most 16 MiB (4 MiB per file, 256 files, 8 levels deep);
- holds a link, an encrypted file, a duplicate name, or a path with `..`, an
  absolute path, a drive letter, a backslash, a stream (`:`) or a Windows
  device name;
- contains another plugin id or another version than the entry names, or no
  entry file.

The archive is unpacked next to the plugins folder and moved into place only
when everything checks out, so a failed install or update leaves the
installed version as it was. An update replaces the whole folder: files the
new version does not contain are gone. Plugin settings and stored values live
outside the folder and stay.

`packaging/plugin-index.py` builds such zips (stored, sorted, fixed
timestamps, so the same files always hash the same) and updates the index.

## Starter set

The release zip carries this `plugins/` folder next to `spotifast.exe`. On the
first run, each plugin folder in it that the plugins folder does not have yet
is copied over, switched off: the owner enables it on the Plugins page. Afterwards the starter set is not consulted again, so a plugin
you removed stays removed; updates come through the catalog.
