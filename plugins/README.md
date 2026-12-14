# Writing Spotifast plugins

Plugins are small Lua 5.4 programs that run inside Spotifast in a sandbox.
They can react to playback, read the player's state, control playback, draw
panels, pages and overlays, add buttons, menu items and shortcuts, recolour
the interface, store data and (with the owner's permission) talk to a few web
hosts.

A plugin is a folder with a `plugin.toml` manifest and a Lua entry file:

```
my-plugin/
  plugin.toml
  main.lua
```

```toml
# plugin.toml
id = "my-plugin"
name = "My plugin"
version = "0.1.0"
api_version = 1
entry = "main.lua"
```

```lua
-- main.lua
spotifast.on("track_changed", function(track)
  spotifast.toast("Now playing: " .. track.title)
end)
```

Put the folder in Spotifast's plugins folder (Plugins page, "Open plugins
folder"), and it shows up on the Plugins page, running.

This documentation is for plugin authors. It describes exactly what the
current host (plugin API version 1) provides.

## Guide

| Page | What is in it |
|---|---|
| [Getting started](docs/getting-started.md) | Where plugins live, the edit-and-reload loop, errors and logging |
| [Manifest](docs/manifest.md) | `plugin.toml`: identity, settings schema, permissions |
| [Events](docs/events.md) | `spotifast.on` and every event payload |
| [Player](docs/player.md) | Getters (`now_playing`, `queue`, ...) and controls (`play`, `seek`, ...) |
| [Theme](docs/theme.md) | Reading the palette and overriding its colours |
| [Drawing](docs/drawing.md) | Overlay, panel, page and mini-player window; the `ui` and `painter` objects |
| [Slots and animation](docs/slots.md) | Wrapping or replacing the cover, now-playing block, lyrics and playbar; tweens |
| [Buttons, menus, shortcuts, dialogs](docs/interface.md) | Everything that adds controls to the app, hiding built-in buttons, switching built-in features on, plus toasts |
| [Storage and settings](docs/storage-settings.md) | `spotifast.storage` and `spotifast.settings` |
| [Network](docs/network.md) | `spotifast.http` and the network permission |
| [Graphics driver](docs/gpu-driver.md) | `spotifast.gpu` and the `gpu_driver` permission |
| [Spotify DJ](docs/dj.md) | `spotifast.enable("dj")` and `spotifast.dj`: the switch that shows and plays Spotify's DJ |
| [Utilities](docs/utilities.md) | `log`, `json`, `text`, `require` |
| [Sandbox](docs/sandbox.md) | What Lua can and cannot do, every limit |
| [Publishing](docs/publishing.md) | Packaging and the plugin catalog |
| [Worked example](docs/example.md) | A complete plugin (`listening-log`), annotated |

The plugin catalog format is described in [CATALOG.md](CATALOG.md). Working
plugins to read: [`lumen-lyrics`](lumen-lyrics), [`pip-lyrics`](pip-lyrics)
and [`mini-lyrics`](mini-lyrics), the plugins that ship with Spotifast. They
share the files in their `lib` folders, which a test keeps identical.
[`nvidia-resize-fix`](nvidia-resize-fix), also shipped, is the one that uses
the [graphics driver](docs/gpu-driver.md) permission, and
[`hide-milkdrop`](hide-milkdrop) the one that
[hides a built-in button](docs/interface.md#hiding-built-in-buttons), and
[`profiles`](profiles), a single call to `spotifast.enable`, the one that
switches the profile pages on, and [`spotify-dj`](spotify-dj) the one that
switches on Spotify's [DJ](docs/dj.md), and
[`cover-backdrop`](cover-backdrop), a [backdrop](docs/drawing.md#backdrop)
of the blurred cover, and [`keep-playing`](keep-playing), which reads the `source` of a
[`playback_changed`](docs/events.md#playback_changed) event.
The smallest possible plugin is in [Getting started](docs/getting-started.md) and
a complete one in the [worked example](docs/example.md).

## Conventions in these docs

- Positions in `ms` are milliseconds, volumes are 0 to 100, colours are
  strings such as `"#1db954"`.
- A function that "raises an error" fails the call it was made from. An error
  that escapes a handler or a draw callback stops the plugin (see
  [Getting started](docs/getting-started.md#errors)).
- "The owner" is the person running Spotifast.
