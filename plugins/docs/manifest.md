# Manifest (`plugin.toml`)

`plugin.toml` sits at the top of the plugin folder. Unknown keys are ignored,
so a manifest written for a later host still loads where it can.

```toml
id = "now-card"
name = "Now card"
version = "1.2.0"
author = "Your Name"
description = "Shows the current track in a panel."
api_version = 1
entry = "main.lua"

[permissions]
network = ["api.example.com"]

[[settings]]
key = "compact"
type = "bool"
label = "Compact layout"
default = false
```

## Identity

| Key | Required | Rules |
|---|---|---|
| `id` | yes | Lowercase letters, digits, `-` and `_`, at most 64 characters, not starting with `-` or `_`. Must equal the folder name. |
| `name` | yes | Shown on the Plugins page. Not empty. |
| `version` | yes | Not empty. Use dotted numbers (`1.2.3`): the catalog compares them to offer updates. |
| `author` | no | Shown under the name. |
| `description` | no | Shown under the name. |
| `icon` | no | A `png` or `jpeg` file inside the plugin folder, for example `icon = "icon.png"`, shown as the plugin's square icon on the Plugins page. At most 1 MB and 1024 x 1024 pixels; it must stay inside the folder (no `..`, no absolute path, no symlink). Square works best; other shapes are cropped in the middle. Without one, or with one that cannot be used, the page draws the plugin's initials on a colour taken from its id; a bad icon never stops the plugin. |
| `api_version` | yes | Must be `1`. |
| `entry` | yes | Lua file to run, relative to the folder. It must stay inside the folder (no `..`, no absolute path, no symlink pointing outside) and be at most 1 MiB. |

A manifest that breaks a rule makes the plugin `Failed`, with the reason shown
on the Plugins page.

## `[permissions]`

```toml
[permissions]
network = ["api.example.com", "data.example.org"]
```

`network` lists the hosts the plugin may send HTTP requests to. Up to 16
hosts; each is a plain lowercase DNS name or IPv4 address with at least one
dot (or `localhost`, which cannot be reached over https), without scheme, port, path, user name or wildcard.
Nothing is allowed until the owner approves the list. See
[Network](network.md).

```toml
[permissions]
gpu_driver = true
```

`gpu_driver` (default `false`) asks to set NVIDIA's OpenGL present method to
native for Spotifast, which stops GPU memory from growing on every window
resize. Nothing changes until the owner allows it. See
[Graphics driver](gpu-driver.md).

## `[[settings]]`

Each `[[settings]]` table declares one setting the owner can change in
the plugin's detail view on the Plugins page. At most 64 settings per plugin, keys unique. The plugin
reads them with `spotifast.settings` and hears about changes through the
`settings_changed` event; see [Storage and settings](storage-settings.md).

| Field | Applies to | Meaning |
|---|---|---|
| `key` | all | Required. Lowercase letters, digits, `-` and `_`, at most 64 characters. |
| `type` | all | Required: `bool`, `number`, `string`, `choice` or `color`. |
| `label` | all | Shown in the plugin's detail view (at most 200 characters). Defaults to the key. |
| `description` | all | Help text under the label. |
| `default` | all | Initial value. Without it: `false`, the `min`, `""`, the first choice, `"#ffffff"`. It must fit the type or the manifest is refused. |
| `min`, `max` | `number` | Required, `min <= max`. Values are clamped into the range. |
| `step` | `number` | Optional slider step, greater than zero. |
| `choices` | `choice` | Required: 1 to 64 non-empty strings. |

Value rules:

- `bool`: `true` or `false`.
- `number`: a finite number, clamped to `min..max`. A TOML integer default is
  fine.
- `string`: text of at most 1024 characters.
- `choice`: one of `choices`; anything else is rejected.
- `color`: `#rrggbb` or `#rrggbbaa`, stored in lowercase.

A stored value that no longer fits (for example after you edit the schema)
falls back to the default.

```toml
[[settings]]
key = "speed"
type = "number"
label = "Speed"
min = 0.5
max = 4
step = 0.5
default = 1

[[settings]]
key = "mode"
type = "choice"
choices = ["calm", "lively"]
default = "calm"

[[settings]]
key = "tint"
type = "color"
default = "#ff8800"

[[settings]]
key = "greeting"
type = "string"
label = "Greeting"
default = "Hi"
```
